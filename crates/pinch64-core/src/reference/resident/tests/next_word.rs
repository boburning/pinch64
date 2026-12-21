// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

#[test]
fn count_after_a_register_run_observes_its_issue_tick_and_owes_the_interlock() {
    let mut start = warm(&[
        0x2409_0001, // addiu t1, zero, 1
        0x2529_0002, // addiu t1, t1, 2
        0x400a_4800, // mfc0 t2, Count
        0x0149_5821, // addu t3, t2, t1
    ]);
    start.cpu.gpr[10] = 17;
    // Count is one at issue, two ticks after entry. RAM now says to set t2 to 42.
    start.ram[0x1008..0x100c].copy_from_slice(&0x240a_002au32.to_be_bytes());
    for issues in [2, 3] {
        for cut in [
            budget(issues),
            RunRequest {
                event_at: Some(GuestTime::from_ticks(issues + 1)),
                ..budget(10)
            },
        ] {
            let mut guest = copy(&start);
            guest.device_deadlines = guest.next_device_deadlines();
            let mut oracle = copy(&start);
            let run = guest.run_resident::<false>(&cut, 0).unwrap();
            assert_eq!(run.retired, issues);
            assert_eq!(guest.cpu.pc.0, ENTRY.0 + 4 * issues);
            assert_eq!(guest.cpu.time.ticks(), issues);
            assert_eq!(guest.cpu.gpr[9], 3);
            assert_eq!(guest.cpu.gpr[10], if issues == 2 { 17 } else { 1 });
            assert_eq!(guest.cpu_stall.unwrap().pending, u32::from(issues == 3));
            assert_eq!(oracle.run_integer_ir(budget(issues)).run.retired, issues);
            assert_eq!(guest.state_digest(), oracle.state_digest());

            let mut restored = copy(&guest);
            let rest = budget(4 - issues);
            assert_eq!(restored.run(rest), oracle.run_integer_ir(rest).run);
            assert_eq!(restored.cpu.time.ticks(), 5);
            assert_eq!(restored.cpu.gpr[11], 4);
            assert_eq!(restored.state_digest(), oracle.state_digest());
        }
    }
}

#[test]
fn a_register_run_at_a_page_end_retranslates_the_next_word() {
    let mut guest = mapped();
    // The next virtual page maps to physical 0x3000.
    let tlb = &mut guest.cop0.as_mut().unwrap().tlb;
    assert!(tlb.write_word(2, (3 << 6) | 0x1e));
    assert!(tlb.execute(TlbOperation::WriteIndexed));
    guest.cpu.pc = VirtualAddress(0x0040_1ff8);
    // A stale offset or a physical increment would select a different marker.
    for (address, word) in [
        (0x1fe0, 0x2409_0001_u32),
        (0x1ff8, 0x2409_0002),
        (0x1ffc, 0x2529_0003),
        (0x2000, 0x2409_0004),
        (0x3000, 0x2529_0006),
    ] {
        guest.ram[address..address + 4].copy_from_slice(&word.to_be_bytes());
    }
    guest.fetch_instruction(guest.cpu.pc).unwrap();

    let mut oracle = copy(&guest);
    let run = guest.run_resident::<false>(&budget(3), 0).unwrap();
    assert_eq!(run.retired, 3);
    assert_eq!(guest.cpu.pc, VirtualAddress(0x0040_2004));
    assert_eq!(guest.cpu.time.ticks(), 3);
    assert_eq!(guest.cpu.gpr[9], 11);
    assert_eq!(guest.cpu_stall.unwrap().pending, 44);
    assert_eq!(oracle.run_integer_ir(budget(3)).run.retired, 3);
    assert_eq!(guest.state_digest(), oracle.state_digest());
}
