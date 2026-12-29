// SPDX-License-Identifier: GPL-3.0-or-later

//! Checkpoints cross requests and sessions. Compare guest effects and
//! clocks with uninterrupted runs, and check host counters separately.

use super::{
    CODE, CartridgeCpu, ExecutionExit, GUEST, InterpreterStats, PhysicalAddress, STOP,
    VirtualAddress, boot, budget, mapping_program, payload, rsp, stopped, until,
};
use pinch64_hybrid_machine::{Machine, RdpOutput, Snapshot, SnapshotBuild, SnapshotError};

#[test]
fn restoring_a_call_slot_keeps_the_link_and_hot_data_line() {
    let mut whole = payload(GUEST);
    assert_eq!(whole.run(budget(100)), stopped(9));
    let mut writer = payload(GUEST);
    assert_eq!(writer.run(budget(6)).retired, 6);
    let slot = writer.observe_cpu();
    assert_eq!(slot.pc.0, CODE + 24);
    assert_eq!(slot.delay_slot.unwrap().resume_pc.0, CODE + 32);
    let bytes = writer.snapshot_bytes().unwrap();

    // A fresh, still exact machine must resume directly in the slot.
    // Neither the branch nor a second handoff can be run here.
    let mut reader = CartridgeCpu::request(boot(GUEST)).unwrap();
    reader.restore(&bytes).unwrap();
    assert_eq!(reader.position(), super::position::at(6, 0));
    assert_eq!(reader.takeover(), Some(slot.time));
    assert_eq!(reader.observe_cpu(), slot);
    assert_eq!(reader.stats(), InterpreterStats::default());
    assert_eq!(reader.run(budget(100)), stopped(3));
    assert_eq!(reader.position(), super::position::at(9, 0));
    assert_eq!(reader.position(), whole.position());
    assert_eq!(writer.position(), super::position::at(6, 0));
    assert_eq!(reader.observe_cpu().register(31), Some(CODE + 28));
    assert_eq!(reader.observe_word(PhysicalAddress(0x20004)), Some(0x1235));
    assert_eq!(reader.state_digest(), whole.state_digest());
    assert_eq!(
        reader.stats(),
        InterpreterStats {
            first_pc: Some(VirtualAddress(CODE + 32)),
            retired: 2, // MFC0 in the slot stepped in the reference machine
            fills: 1,   // next code line but the same physical data line
            stalls: 1,
            ..InterpreterStats::default()
        }
    );
    assert_eq!(writer.observe_cpu(), slot);
    assert!(writer.snapshot_bytes().unwrap() == bytes);
}

#[test]
fn restoring_exact_boot_and_reset_each_wait_for_the_loader() {
    const LOADER: u64 = 0xffff_ffff_803f_f880;
    let mut c = CartridgeCpu::request_with_rsp(boot(GUEST)).unwrap();
    let cold = c.state_digest();
    assert_eq!(c.run(until(LOADER)).exit, ExecutionExit::ReachedPc);
    assert_eq!(c.takeover(), None);
    let pending = c.snapshot_bytes().unwrap();
    let booted = c.state_digest();
    assert_eq!(c.run(until(CODE)).exit, ExecutionExit::ReachedPc);
    let time = c.takeover().unwrap();
    assert_eq!(c.run(budget(100)), stopped(9));
    let end = c.state_digest();
    let stats = c.stats();

    c.restore(&pending).unwrap();
    assert_eq!(c.state_digest(), booted);
    assert_eq!(c.takeover(), None);
    assert_eq!(c.stats(), InterpreterStats::default());
    assert_eq!(c.run(until(CODE)).exit, ExecutionExit::ReachedPc);
    assert_eq!(c.takeover(), Some(time));
    assert_eq!(c.stats().first_pc, Some(VirtualAddress(LOADER)));
    assert_eq!(c.run(budget(100)), stopped(9));
    assert_eq!(c.state_digest(), end);

    c.reset(boot(GUEST)).unwrap();
    assert_eq!(c.state_digest(), cold);
    assert_eq!(c.takeover(), None);
    assert_eq!(c.rsp_retired(), Some(0));
    assert_eq!(c.stats(), InterpreterStats::default());
    assert_eq!(c.run(until(CODE)).exit, ExecutionExit::ReachedPc);
    assert_eq!(c.takeover(), Some(time));
    assert_eq!(c.run(budget(100)), stopped(9));
    assert_eq!(c.stats(), stats);
    assert_eq!(c.state_digest(), end);
}

#[test]
fn rewinding_a_tlb_write_discards_the_later_translation() {
    let mut c = payload(&mapping_program());
    assert_eq!(c.run(budget(14)).retired, 14);
    let first = c.snapshot_bytes().unwrap(); // 0x00200000 -> 0x20000
    assert_eq!(c.run(budget(7)).retired, 7); // PFN 0x22, store permitted
    assert_eq!(c.observe_word(PhysicalAddress(0x22000)), Some(72));
    let second = c.state_digest();
    c.restore(&first).unwrap();
    assert_eq!(c.observe_word(PhysicalAddress(0x22000)), Some(71));
    assert_eq!(c.run(budget(1)).retired, 1);
    assert_eq!(c.observe_cpu().register(16), Some(41));
    assert_eq!(c.stats().retired, 1);
    assert_eq!(c.run(budget(6)).retired, 6);
    assert_eq!(c.state_digest(), second);
}

#[test]
fn an_active_restore_counts_possible_inexact_until_the_next_write() {
    for mode in [0, 1] {
        let mut words = crate::kernel_tests::halfway_program(mode);
        words.push(STOP);
        let mut c = payload(&words);
        assert_eq!(c.run(budget(11)).retired, 11);
        let before_cfc1 = c.snapshot_bytes().unwrap();
        assert_eq!(c.run(budget(10)), stopped(3));
        let end = c.state_digest();
        assert_eq!(c.stats().inexact_reads, u64::from(mode));
        c.restore(&before_cfc1).unwrap();
        assert_eq!(c.run(budget(10)), stopped(3));
        assert_eq!(c.stats().inexact_reads, 1);
        assert_eq!(c.state_digest(), end);
        assert_eq!(&c.observe_cpu().registers()[5..7], &[u64::from(mode), 0]);
    }
}

#[test]
fn a_running_rsp_resumes_in_the_slot_with_the_readers_interpreter() {
    // CLR_HALT and a semaphore write (two issues and a 38-tick
    // uncached wait) give the SP 80 half ticks. At three per word
    // that's 25 NOPs and a JAL with two half ticks left over.
    let mut imem = vec![0; 25];
    imem.extend([
        0x0c00_001d, // JAL 116, link 108
        0x2401_002a, // ADDIU r1, zero, 42
        0x2401_dead,
        0,
        0xac01_0080,
        0xac1f_0084,
        0x0000_000d, // BREAK
    ]);
    let mut cpu = rsp::setup(&imem);
    // Keep the launch and probes within one guest instruction line.
    while cpu.len() % 8 != 2 {
        cpu.push(0);
    }
    let launch = rsp::start(&mut cpu, false);
    cpu.extend([
        0xad20_001c, // SW zero, SP_SEMAPHORE to end the slice
        0,           // one more CPU tick buys the slot only with the saved credit
        0x8d50_0000, // LW s0, SP_PC
    ]);
    rsp::wait_for_halt(&mut cpu);
    cpu.extend([0x8d12_0080, 0x8d13_0084, STOP]);

    let mut start = boot(&cpu);
    assert_eq!(start.run(until(CODE)).exit, ExecutionExit::ReachedPc);
    let mut c = CartridgeCpu::request_with_rsp(start).unwrap();
    let mut rust = CartridgeCpu::request(boot(&cpu)).unwrap();
    assert_eq!(
        c.run(until(CODE + launch as u64 * 4)).exit,
        ExecutionExit::ReachedPc
    );
    assert_eq!(c.rsp_retired(), Some(0));
    let at = c.observe_cpu().time.ticks();
    assert_eq!(c.run(budget(2)).retired, 2);
    assert_eq!(c.observe_cpu().time.ticks() - at, 40);
    assert_eq!(c.rsp_retired(), Some(26));
    let bytes = c.snapshot_bytes().unwrap();
    rust.restore(&bytes).unwrap();
    assert_eq!(rust.rsp_retired(), None);
    let tail = c.run(budget(100));
    assert_eq!(tail, stopped(tail.retired));
    assert_eq!(c.observe_cpu().register(16), Some(116));
    assert_eq!(&c.observe_cpu().registers()[18..=19], &[42, 108]);
    assert_eq!(c.rsp_retired(), Some(29)); // BREAK steps in the reference
    let end = c.state_digest();
    // Restoring the Rust reader's checkpoint keeps C selected, with
    // fresh counters and no stale SP registers or task progress.
    c.restore(&rust.snapshot_bytes().unwrap()).unwrap();
    assert_eq!(c.rsp_retired(), Some(0));
    assert_eq!(c.run(budget(100)), tail);
    assert_eq!(c.rsp_retired(), Some(3));
    assert_eq!(c.state_digest(), end);
    assert_eq!(rust.run(budget(100)), tail);
    assert_eq!(rust.state_digest(), end);
    assert_eq!(rust.rsp_retired(), None);
}

#[test]
fn the_checkpoint_requires_the_diagnostic_tag_and_exact_build() {
    // Keep the nested v3 snapshot intact except for the source identity.
    // A valid CRC and identical layout do not authorize another build.
    const TAG: &[u8] = b"pinch64/hybrid-cartridge/v1\0";
    let mut c = payload(GUEST);
    assert_eq!(c.run(budget(6)).retired, 6);
    let mut bytes = c.snapshot_bytes().unwrap();
    let before = (c.state_digest(), c.stats());
    let bad = Err(SnapshotError::Incompatible);
    let inner = bytes.strip_prefix(TAG).unwrap();
    assert_eq!(c.restore(inner), bad);
    assert_eq!(Snapshot::build(inner), Ok(SnapshotBuild::This));
    let inner = &mut bytes[TAG.len()..];
    let header = b"pinch64/snapshot/v3\0";
    assert!(inner.starts_with(header));
    inner[header.len()] ^= 1;
    let (payload, trailer) = inner.split_at_mut(inner.len() - 4);
    trailer.copy_from_slice(&crc32fast::hash(payload).to_le_bytes());
    assert_eq!(Snapshot::build(inner), Ok(SnapshotBuild::Other));
    assert_eq!(c.restore(&bytes), bad);
    assert_eq!((c.state_digest(), c.stats()), before);
}

#[test]
fn rejected_inputs_keep_both_machines_and_the_pending_branch() {
    let mut c = payload(GUEST);
    assert_eq!(c.run(budget(6)).retired, 6);
    let before = (c.state_digest(), c.stats(), c.takeover());
    let mut bytes = c.snapshot_bytes().unwrap();
    let plain = boot(GUEST);
    assert!(Snapshot::from_bytes(&bytes, &plain).is_err());
    let bad = Err(SnapshotError::Incompatible);
    assert_eq!(c.restore(&plain.snapshot_bytes()), bad);
    let other = CartridgeCpu::request(boot(&[STOP])).unwrap();
    assert_eq!(c.restore(&other.snapshot_bytes().unwrap()), bad);
    let rumble = Machine::start_cartridge_ipl3_with_rumble_pak(
        super::CartridgeImage::from_bytes(super::cartridge(GUEST)).unwrap(),
        None,
    )
    .unwrap();
    let mut rumble = CartridgeCpu::request(rumble).unwrap();
    assert_eq!(rumble.restore(&bytes), bad);
    assert_eq!(c.restore(&rumble.snapshot_bytes().unwrap()), bad);
    let mut rendered = boot(GUEST);
    assert!(rendered.set_rdp_output(RdpOutput::Host));
    let mut rendered = CartridgeCpu::request(rendered).unwrap();
    assert_eq!(rendered.restore(&bytes), bad);
    assert_eq!(c.restore(&rendered.snapshot_bytes().unwrap()), bad);
    assert!(c.restore(&bytes[..bytes.len() - 1]).is_err());
    *bytes.last_mut().unwrap() ^= 1;
    assert_eq!(c.restore(&bytes), Err(SnapshotError::InvalidState));

    let mut advanced = boot(GUEST);
    assert_eq!(advanced.run(budget(1)).retired, 1);
    let mut different_output = boot(GUEST);
    assert!(different_output.set_rdp_output(RdpOutput::Host));
    for input in [advanced, boot(&[STOP]), different_output] {
        let original = input.state_digest();
        assert_eq!(c.reset(input).unwrap_err().state_digest(), original);
    }
    assert_eq!((c.state_digest(), c.stats(), c.takeover()), before);
    assert_eq!(c.run(budget(100)), stopped(3));
    assert_eq!(c.observe_word(PhysicalAddress(0x20004)), Some(0x1235));
}
