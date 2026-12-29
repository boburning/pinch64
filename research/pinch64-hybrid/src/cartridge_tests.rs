// SPDX-License-Identifier: GPL-3.0-or-later

//! Public guests, with the ELF packaging from fast_engine/guests.rs.
//! These use the ordinary core as an independent boot and register control.

mod bus;
mod checkpoint;
mod draw;
mod events;
mod functions;
mod position;
mod replay;
mod restore;
mod rsp;

use pinch64_core as exact;
use pinch64_hybrid_machine::{
    CartridgeCpu, CartridgeImage, Engine, ExecutionExit, GuestTime, InterpreterStats, Machine,
    PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const LOAD: u32 = 0x8001_0000;
const CODE: u64 = 0xffff_ffff_8001_0000;
const STOP: u32 = 0xbd12_0000; // CACHE with reserved selector 0x12
const GUEST: &[u32] = &[
    0x3c08_8002, // lui t0, 0x8002
    0x2409_1234, // addiu t1, zero, 0x1234
    0xad09_0000, // sw t1, 0(t0)
    0x8d10_0000, // lw s0, 0(t0)
    0x2611_0001, // addiu s1, s0, 1
    0x0c00_4008, // jal entry + 32
    0x4012_7800, // mfc0 s2, PRId in the slot (reference only)
    0x2411_dead, // skipped
    0xad11_0004, // sw s1, 4(t0)
    0x8d13_0004, // lw s3, 4(t0)
    STOP,
];

fn cartridge(words: &[u32]) -> Vec<u8> {
    let half = |value: u16| value.to_be_bytes().to_vec();
    let word = |value: u32| value.to_be_bytes().to_vec();
    let bytes = 4 * words.len() as u32;
    let mut elf = b"\x7fELF\x01\x02\x01\0\0\0\0\0\0\0\0\0".to_vec();
    elf.extend([half(2), half(8), word(1), word(LOAD), word(52), word(0)].concat());
    elf.extend([word(0x2000_0000), half(52), half(32), half(1)].concat());
    elf.extend([half(40), half(0), half(0)].concat());
    elf.extend([word(1), word(128), word(LOAD), word(LOAD), word(bytes)].concat());
    elf.extend([word(bytes), word(7), word(16)].concat());
    elf.resize(128, 0);
    elf.extend(words.iter().flat_map(|word| word.to_be_bytes()));
    let mut rom =
        include_bytes!("../../../crates/pinch64-core/tests/fixtures/libdragon-ipl3-prod.z64")
            .to_vec();
    rom.resize(rom.len().next_multiple_of(256) + 2 * 256, 0);
    rom.extend(elf);
    rom.resize(rom.len().next_multiple_of(0x1000), 0);
    rom
}

fn boot(words: &[u32]) -> Machine {
    Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(cartridge(words)).unwrap()).unwrap()
}

fn ordinary_at(pc: u64) -> (exact::Machine, RunReport) {
    let mut m = exact::Machine::start_cartridge_ipl3(
        exact::CartridgeImage::from_bytes(cartridge(GUEST)).unwrap(),
    )
    .unwrap();
    let r = m.run(exact::RunRequest {
        instruction_budget: 10_000_000,
        stop_at: Some(exact::VirtualAddress(pc)),
        event_at: None,
    });
    assert_eq!(r.exit, exact::ExecutionExit::ReachedPc);
    (
        m,
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: r.retired,
        },
    )
}

fn budget(instruction_budget: u64) -> RunRequest {
    RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    }
}

fn until(pc: u64) -> RunRequest {
    RunRequest {
        stop_at: Some(VirtualAddress(pc)),
        ..budget(10_000_000)
    }
}

fn stopped(retired: u64) -> RunReport {
    RunReport {
        exit: ExecutionExit::UnsupportedInstruction { word: STOP },
        retired,
    }
}

// Pending costs from the last IPL3 word are due before the next word
// issues. The ordinary CPU charges one retirement tick for that word,
// leaving its own stall for the next request.
fn issue_tick(m: &mut exact::Machine) -> u64 {
    let before = m.observe_cpu().time.ticks();
    let r = m.run(exact::RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(r.retired, 1);
    let tick = m.observe_cpu().time.ticks() - 1;
    assert!(tick > before);
    tick
}

#[test]
fn a_request_at_reset_waits_for_the_ipl3_loader_in_ram() {
    // The production IPL3 in this fixture copies its second stage to the
    // top of base RDRAM. That code runs before the ELF entry point.
    const LOADER: u64 = 0xffff_ffff_803f_f880;
    let mut c = CartridgeCpu::request(boot(GUEST)).unwrap();
    let reset = c.state_digest();
    assert_eq!(
        c.run(budget(0)),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 0
        }
    );
    assert_eq!(c.state_digest(), reset);
    assert_eq!(c.takeover(), None);
    assert_eq!(c.stats(), InterpreterStats::default());
    let (mut control, booted) = ordinary_at(LOADER);
    assert_eq!(c.run(until(LOADER)), booted);
    assert_eq!(c.takeover(), None);
    assert_eq!(c.stats(), InterpreterStats::default());
    assert_eq!(c.state_digest(), control.state_digest());
    let first = issue_tick(&mut control);
    assert_eq!(c.run(budget(0)).retired, 0);
    // A host deadline in the outgoing stall precedes the handoff, even
    // when the next PC is already eligible.
    let at = GuestTime::from_ticks(first - 1);
    let stop = c.run(RunRequest {
        event_at: Some(at),
        ..budget(1)
    });
    assert_eq!(
        stop,
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 0
        }
    );
    assert_eq!(c.observe_cpu().time, at);
    assert_eq!(c.takeover(), None);
    assert_eq!(c.run(until(CODE)).exit, ExecutionExit::ReachedPc);
    assert_eq!(c.takeover().unwrap().ticks(), first);
    assert_eq!(c.stats().first_pc, Some(VirtualAddress(LOADER)));
    assert!(c.stats().retired > 0);
    assert_eq!(c.run(budget(100)), stopped(9));
    assert_eq!(c.observe_word(PhysicalAddress(0x20004)), Some(0x1235));
}

#[test]
fn exact_boot_hands_the_live_cartridge_to_c_and_back_for_a_slot() {
    let mut m = boot(GUEST);
    let (mut control, booted) = ordinary_at(CODE);
    assert_eq!(m.run(until(CODE)), booted);
    let mut c = CartridgeCpu::request(m).unwrap();
    assert_eq!(c.state_digest(), control.state_digest());
    let first = issue_tick(&mut control);
    assert_eq!(c.run(budget(100)), stopped(9));
    assert_eq!(c.takeover().unwrap().ticks(), first);
    assert_eq!(
        c.stats(),
        InterpreterStats {
            first_pc: Some(VirtualAddress(CODE)),
            retired: 8,    // six words up to the slot, then two at the target
            fills: 2,      // two 32-byte code lines
            data_fills: 1, // two words of the same line
            stalls: 3,     // sw before lw twice, and lw to addiu
            inexact_reads: 0,
        }
    );
    let cpu = c.observe_cpu();
    assert_eq!(cpu.pc.0, CODE + 40);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(&cpu.registers()[16..=19], &[0x1234, 0x1235, 0x0b22, 0x1235]);
    assert_eq!(cpu.register(31), Some(CODE + 28));
    assert_eq!(c.observe_word(PhysicalAddress(0x20000)), Some(0x1234));
    assert_eq!(c.observe_word(PhysicalAddress(0x20004)), Some(0x1235));
    let report = control.run(exact::RunRequest {
        instruction_budget: 100,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(report.retired, 8); // issue_tick already retired the first word
    assert_eq!(
        report.exit,
        exact::ExecutionExit::UnsupportedInstruction { word: STOP }
    );
    assert_eq!(cpu.registers(), control.observe_cpu().registers());
}

#[test]
fn cutting_at_the_refused_slot_preserves_the_branch_and_cartridge_state() {
    let mut m = boot(GUEST);
    assert_eq!(m.run(until(CODE)).exit, ExecutionExit::ReachedPc);
    let entry = m.snapshot();
    let mut whole = CartridgeCpu::request(m).unwrap();
    let mut second = boot(GUEST);
    second.restore(&entry);
    let mut cut = CartridgeCpu::request(second).unwrap();

    assert_eq!(whole.run(budget(100)), stopped(9));
    assert_eq!(cut.stats(), InterpreterStats::default());
    assert_ne!(cut.observe_word(PhysicalAddress(0x20000)), Some(0x1234));
    assert_eq!(
        cut.run(budget(6)),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 6
        }
    );
    assert_eq!(cut.stats().retired, 6);
    // Independent C2 costs. One code and one data fill, a store
    // interlock and the load-use wait precede the reference slot.
    assert_eq!(
        cut.observe_cpu().time.ticks() - cut.takeover().unwrap().ticks(),
        6 + 2 * 44 + 2
    );
    let slot = cut.observe_cpu().delay_slot.unwrap();
    assert_eq!((slot.branch_pc.0, slot.resume_pc.0), (CODE + 20, CODE + 32));
    assert_eq!(cut.observe_cpu().pc.0, CODE + 24);
    assert_eq!(cut.run(budget(1)).retired, 1);
    assert_eq!(cut.stats().retired, 6);
    assert_eq!(cut.observe_cpu().pc.0, CODE + 32);
    assert_eq!(cut.observe_cpu().register(18), Some(0x0b22));
    let resumed = cut.observe_cpu().time.ticks();
    assert_eq!(cut.run(budget(100)), stopped(2));
    // Second code line, same data line and one more store interlock.
    assert_eq!(cut.observe_cpu().time.ticks() - resumed, 2 + 44 + 1);
    assert_eq!(whole.stats(), cut.stats());
    assert_eq!(whole.observe_cpu(), cut.observe_cpu());
    assert_eq!(whole.state_digest(), cut.state_digest());
    assert_eq!(cut.run(budget(1)), stopped(0));
    assert_eq!(whole.stats(), cut.stats());
    assert_eq!(whole.observe_cpu(), cut.observe_cpu());
}

#[test]
fn a_request_in_a_live_slot_waits_for_the_resume_pc() {
    let mut m = boot(GUEST);
    assert_eq!(m.run(until(CODE + 24)).exit, ExecutionExit::ReachedPc);
    assert_eq!(m.observe_cpu().delay_slot.unwrap().resume_pc.0, CODE + 32);
    let mut c = CartridgeCpu::request(m).unwrap();
    assert_eq!(c.run(budget(1)).retired, 1);
    assert_eq!(c.observe_cpu().pc.0, CODE + 32);
    assert_eq!(c.takeover(), None);
    assert_eq!(c.run(budget(100)), stopped(2));
    assert_eq!(c.stats().first_pc, Some(VirtualAddress(CODE + 32)));
    assert_eq!(c.observe_cpu().register(19), Some(0x1235));
}

#[test]
fn a_dirty_exact_store_reaches_the_first_c_load() {
    let mut m = boot(GUEST);
    assert_eq!(m.run(until(CODE + 12)).exit, ExecutionExit::ReachedPc);
    let address = PhysicalAddress(0x20000);
    let mut cached = [0; 4];
    m.load_for_host(address, &mut cached).unwrap();
    assert_eq!(u32::from_be_bytes(cached), 0x1234);
    assert_ne!(m.observe_word(address), Some(0x1234));
    let mut c = CartridgeCpu::request(m).unwrap();
    assert_eq!(c.run(budget(0)).retired, 0);
    assert_eq!(c.takeover(), None);
    assert_eq!(c.run(budget(100)), stopped(6));
    assert_eq!(c.stats().first_pc, Some(VirtualAddress(CODE + 12)));
    assert_eq!(c.observe_word(address), Some(0x1234));
    assert_eq!(c.observe_cpu().register(16), Some(0x1234));
}

#[test]
fn a_conflicting_request_or_diagnostic_returns_the_original_machine() {
    let mut fast = boot(GUEST);
    fast.set_engine(Engine::Fast);
    let diagnostic = Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(cartridge(GUEST)).unwrap(),
        VirtualAddress(0xffff_ffff_b000_0000),
    )
    .unwrap();
    for m in [fast, diagnostic] {
        let before = m.state_digest();
        let returned = CartridgeCpu::request(m).err().unwrap();
        assert_eq!(before, returned.state_digest());
    }
}

fn payload(words: &[u32]) -> CartridgeCpu {
    let mut m = boot(words);
    assert_eq!(m.run(until(CODE)).exit, ExecutionExit::ReachedPc);
    CartridgeCpu::request(m).unwrap()
}

#[test]
fn mi_registers_stay_on_the_bus_between_c_bursts() {
    // MI_INTR_MASK has six clear/set pairs on write and six bits on
    // read. Ordinary RAM would read back the written command instead.
    let mut c = payload(&[
        0x3c08_a430, // lui t0, 0xa430
        0x2409_0aaa, // set all
        0xad09_000c, // sw t1, MI_INTR_MASK
        0x8d10_000c, // lw s0, MI_INTR_MASK
        0x2409_0555, // clear all
        0xad09_000c,
        0x8d11_000c,
        0x2612_0001, // addiu s2, s0, 1
        STOP,
    ]);
    assert_eq!(c.run(budget(100)), stopped(8));
    assert_eq!(&c.observe_cpu().registers()[16..=18], &[63, 0, 64]);
    assert_eq!((c.stats().retired, c.stats().data_fills), (4, 0));
}

fn mapping_program() -> [u32; 27] {
    // ASID 1, 4 KiB even page at 0x00200000. Read the first page
    // read-only, replace the PFN and grant stores, then take D away.
    const TLBWI: u32 = 0x4200_0002;
    [
        0x3c08_8002, // KSEG0 + 0x20000
        0x2409_0029,
        0xad09_0000, // physical 0x20000 = 41
        0x2409_0047,
        0xad09_2000, // physical 0x22000 = 71
        0x4080_0000, // mtc0 zero, Index
        0x4080_2800, // mtc0 zero, PageMask
        0x3c04_0020,
        0x3488_0001,
        0x4088_5000, // mtc0 t0, EntryHi
        0x4080_1800, // mtc0 zero, EntryLo1
        0x2408_0812, // PFN 0x20, uncached, V
        0x4088_1000, // mtc0 t0, EntryLo0
        TLBWI,
        0x8c90_0000, // lw s0, 0(a0)
        0x2408_0896, // PFN 0x22, uncached, V and D
        0x4088_1000,
        TLBWI,
        0x8c91_0000, // lw s1, 0(a0)
        0x2632_0001, // addiu s2, s1, 1
        0xac92_0000, // sw s2, 0(a0)
        0x2408_0892, // same PFN, no D
        0x4088_1000,
        TLBWI,
        0x1000_0002, // b +2
        0xac90_0000, // sw s0, 0(a0) must fault in the slot
        STOP,
    ]
}

#[test]
fn translations_and_store_permissions_follow_live_tlb_writes() {
    use pinch64_hybrid_machine::{Access, TlbFault};
    let mut c = payload(&mapping_program());
    assert_eq!(
        c.run(budget(100)),
        RunReport {
            exit: ExecutionExit::TlbFaultDelivered {
                address: VirtualAddress(0x0020_0000),
                access: Access::Store,
                fault: TlbFault::Modification,
            },
            retired: 25,
        }
    );
    // Ten COP0 instructions. A stale store refusal must not silently
    // turn the successful C store into an eleventh reference step.
    assert_eq!(c.stats().retired, 15);
    assert_eq!(c.position(), position::at(25, 1));
    assert_eq!(&c.observe_cpu().registers()[16..=18], &[41, 71, 72]);
    assert_eq!(c.observe_word(PhysicalAddress(0x20000)), Some(41));
    assert_eq!(c.observe_word(PhysicalAddress(0x22000)), Some(72));
    assert_eq!(
        c.debug_registers().bad_vaddr,
        Some(VirtualAddress(0x0020_0000))
    );
    let exception = c.exception_registers();
    assert_eq!(exception.epc.0, CODE + 24 * 4);
    assert_eq!(exception.cause & 0x8000_007c, 0x8000_0004);
}

#[test]
fn cartridge_cop1_fallback_keeps_the_interpreter_inexact_contract() {
    use crate::kernel_tests::halfway_program;
    // 1 + 2^-24 rounds to 1 both at nearest (C) and toward zero
    // (reference). Only an enabled Inexact can raise the cause.
    for mode in [0, 1, 4, 5, 0x80] {
        let mut words = halfway_program(mode);
        words.push(STOP);
        let mut c = payload(&words);
        let report = c.run(budget(100));
        if mode == 0x80 {
            assert_eq!(
                report,
                RunReport {
                    exit: ExecutionExit::FloatingPointExceptionDelivered,
                    retired: 8,
                }
            );
            let exception = c.exception_registers();
            assert_eq!((exception.epc.0, exception.fcsr), (CODE + 32, 0x1080));
        } else {
            assert_eq!(report, stopped(14));
            assert_eq!(
                &c.observe_cpu().registers()[4..=6],
                &[0x3f80_0000, u64::from(mode), 0],
                "mode {mode}"
            );
            assert_eq!(c.stats().retired, 10 - u64::from(mode & 1));
            // Only the reference ADD.S can report the omission. The CFC1
            // after writing zero to FCSR must no longer count it.
            assert_eq!(c.stats().inexact_reads, u64::from(mode & 1));
        }
    }
}
