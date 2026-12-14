// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Access, DelaySlot, ExecutionExit, LOOP_PC, Machine, NativeCpu, PhysicalAddress, RunReport,
    SoftwareException, VirtualAddress, boot_payload_at, budget, cached_address, copy,
};

const LOAD_PC: VirtualAddress = VirtualAddress(LOOP_PC.0 + 36);
const BACKEDGE: DelaySlot = DelaySlot {
    branch_pc: VirtualAddress(LOOP_PC.0 + 40),
    resume_pc: LOOP_PC,
};
const DATA: u32 = 0x2400;
const LOADED_WORD: u64 = 0xffff_ffff_89ab_cdef;
const FINAL_WRITE: u32 = 0x25cf_0001; // addiu t7, t6, 1

fn boot_lookup(last_prefix_word: u32) -> Machine {
    let mut machine = boot_payload_at(
        &[
            0x2408_0000, // addiu t0, zero, 0
            0x2409_0003, // addiu t1, zero, 3
            0x3c0f_8000, // lui t7, 0x8000
            0x35ef_2400, // ori t7, t7, 0x2400
            0x8dee_0000, // lw t6, 0(t7), warm the data line
            0x240f_001b, // addiu t7, zero, 27
            0x408f_3000, // mtc0 t7, Wired
            0,
            0x250a_0001, // loop: addiu t2, t0, 1
            0x000a_5880, // sll t3, t2, 2
            0x016a_5823, // subu t3, t3, t2
            0x316c_0003, // andi t4, t3, 3
            0x398c_0003, // xori t4, t4, 3
            0x3c0d_8000, // lui t5, 0x8000
            0x35ad_2400, // ori t5, t5, 0x2400
            0x01ac_6821, // addu t5, t5, t4
            last_prefix_word,
            0x8dae_0000, // lw t6, 0(t5)
            0x1509_fff5, // bne t0, t1, loop
            0x2508_0001, // addiu t0, t0, 1
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    for (offset, byte) in (LOADED_WORD as u32).to_be_bytes().into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(DATA + offset as u32), byte)
            .unwrap();
    }
    machine.cop0.as_mut().unwrap().status &= !7;
    machine.cpu.gpr[16] = 1;
    assert_eq!(machine.run(budget(8)).retired, 8);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    let tlb = &machine.cop0.as_ref().unwrap().tlb;
    assert_eq!(tlb.read_word(6), Some(27));
    assert_eq!(tlb.read_word(1), Some(31));
    machine
}

#[test]
fn native_register_prefix_retires_writes_before_a_faulting_computed_load() {
    let mut machine = boot_lookup(FINAL_WRITE);
    let mut whole_run = copy(&machine);
    // The aligned first lap warms both instruction lines and takes the edge.
    assert_eq!(machine.run(budget(12)).retired, 12);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cop0.as_ref().unwrap().tlb.read_word(1), Some(29));
    let now = machine.cpu.time.ticks();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&budget(100), 0, BACKEDGE, &mut native),
        Some(9)
    );
    assert_eq!(reference.run(budget(9)).retired, 9);
    let stats = native.stats();
    assert_eq!(
        (
            stats.entries,
            stats.side_exits,
            stats.iterations,
            stats.retired
        ),
        (1, 1, 0, 9)
    );
    assert_eq!((stats.reads, stats.writes), (0, 0));
    let cpu = machine.observe_cpu();
    let address = cached_address(DATA + 1);
    assert_eq!(cpu.pc, LOAD_PC);
    assert_eq!(cpu.time.ticks(), now + 9);
    assert_eq!(cpu.delay_slot, None);
    for (register, value) in [
        (8, 1),
        (10, 2),
        (11, 6),
        (12, 1),
        (13, address.0),
        (14, LOADED_WORD),
        (15, 0xffff_ffff_89ab_cdf0),
    ] {
        assert_eq!(cpu.register(register), Some(value));
    }
    assert_eq!(machine.cop0.as_ref().unwrap().tlb.read_word(1), Some(30));
    assert_eq!(machine.state_digest(), reference.state_digest());

    let fault = ExecutionExit::AddressErrorDelivered {
        address,
        access: Access::Load,
    };
    let expected = RunReport {
        exit: fault,
        retired: 0,
    };
    assert_eq!(machine.run_native(budget(1), &mut native), expected);
    assert_eq!(reference.run(budget(1)), expected);
    let cop0 = machine.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, LOAD_PC);
    assert_eq!(cop0.bad_vaddr, address);
    assert_eq!(cop0.cause & 0x8000_007c, 0x10); // AdEL with BD clear
    assert_eq!(cop0.tlb.read_word(1), Some(30));
    assert_eq!(machine.state_digest(), reference.state_digest());

    let mut native = NativeCpu::default();
    assert_eq!(
        whole_run.run_native(budget(100), &mut native),
        RunReport {
            exit: fault,
            retired: 21,
        }
    );
    assert_eq!(native.stats().retired, 9);
    assert_eq!(whole_run.state_digest(), reference.state_digest());
}

#[test]
fn native_register_prefix_refuses_eight_writes_followed_by_a_trap() {
    let mut machine = boot_lookup(0x0110_0034); // teq t0, s0
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    // TEQ falls through on the first lap and traps after eight writes on the second.
    let expected = RunReport {
        exit: ExecutionExit::SoftwareExceptionDelivered {
            exception: SoftwareException::Trap,
        },
        retired: 20,
    };
    assert_eq!(machine.run_native(budget(100), &mut native), expected);
    assert_eq!(reference.run(budget(100)), expected);
    let stats = native.stats();
    assert_eq!(
        (stats.unsupported_region, stats.entries, stats.retired),
        (1, 0, 0)
    );
    let cop0 = machine.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, VirtualAddress(LOAD_PC.0 - 4));
    assert_eq!(cop0.cause & 0x8000_007c, 0x34); // trap with BD clear
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_register_prefix_checks_the_full_loop_word_limit() {
    for (words, admitted, address_offset) in [(32, Some(29), 108), (33, None, 112)] {
        let prefix_words = words - 3;
        let mut payload = vec![
            0x2408_0000, // addiu t0, zero, 0
            0x2409_0002, // addiu t1, zero, 2
            0x3c0b_8000, // lui t3, 0x8000
            0x356b_2400, // ori t3, t3, 0x2400
            0,
            0,
            0,
            0,
            0x0100_5021, // loop: addu t2, t0, zero
        ];
        payload.extend(std::iter::repeat_n(
            0x254a_0001,
            (prefix_words - 3) as usize,
        )); // addiu t2, t2, 1
        let displacement = (1 - words as i16) as u16;
        payload.extend([
            0x000a_5080,                           // sll t2, t2, 2
            0x016a_6821,                           // addu t5, t3, t2
            0x8dae_0000,                           // lw t6, 0(t5)
            0x1509_0000 | u32::from(displacement), // bne t0, t1, loop
            0x2508_0001,                           // addiu t0, t0, 1
        ]);
        let mut machine = boot_payload_at(&payload, VirtualAddress(LOOP_PC.0 - 32));
        // The first lap reads the word immediately before the second lap's target.
        let first = DATA + address_offset - 4;
        for (offset, byte) in (LOADED_WORD as u32).to_be_bytes().into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(first + offset as u32), byte)
                .unwrap();
        }
        // Retire an ordinary lap to fill every instruction line, including the slot.
        assert_eq!(machine.run(budget(8 + words)).retired, 8 + words);
        assert_eq!(machine.cpu.pc, LOOP_PC);

        // At 33 words the delay slot alone opens a fifth instruction line.
        if words == 33 {
            super::finish_backedge_wait(&mut machine, 44);
        }

        let edge = DelaySlot {
            branch_pc: VirtualAddress(LOOP_PC.0 + 4 * (words - 2)),
            resume_pc: LOOP_PC,
        };
        let now = machine.cpu.time.ticks();
        let mut reference = copy(&machine);
        let mut native = NativeCpu::default();
        assert_eq!(
            machine.try_native_loop(&budget(100), 0, edge, &mut native),
            admitted,
            "{words} words"
        );
        let stats = native.stats();
        assert_eq!(stats.unsupported_region, u64::from(admitted.is_none()));
        assert_eq!(stats.side_exits, u64::from(admitted.is_some()));
        assert_eq!(stats.retired, admitted.unwrap_or(0));
        assert_eq!((stats.iterations, stats.reads, stats.writes), (0, 0, 0));
        if admitted.is_none() {
            assert_eq!(machine.state_digest(), reference.state_digest());
            assert_eq!(
                machine
                    .run_native(budget(prefix_words), &mut native)
                    .retired,
                prefix_words
            );
        }
        assert_eq!(reference.run(budget(prefix_words)).retired, prefix_words);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.pc, VirtualAddress(LOOP_PC.0 + 4 * prefix_words));
        assert_eq!(cpu.delay_slot, None);
        assert_eq!(cpu.time.ticks(), now + prefix_words);
        assert_eq!(cpu.register(8), Some(1));
        assert_eq!(
            cpu.register(13),
            Some(cached_address(DATA + address_offset).0)
        );
        assert_eq!(cpu.register(14), Some(LOADED_WORD));
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

const WIDE_WORDS: u64 = 40;
const WIDE_BACKEDGE: DelaySlot = DelaySlot {
    branch_pc: VirtualAddress(LOOP_PC.0 + 4 * (WIDE_WORDS - 2)),
    resume_pc: LOOP_PC,
};
const WIDE_LOAD_PC: VirtualAddress = VirtualAddress(LOOP_PC.0 + 44);
const WIDE_SECOND_DATA: u32 = DATA + 52;
const WIDE_SECOND_WORD: u32 = 0x1234_5678;

fn boot_wide_lookup() -> Machine {
    let mut payload = vec![
        0x3c08_8000, // lui t0, 0x8000
        0x3508_2404, // ori t0, t0, 0x2404
        0x2509_0004, // addiu t1, t0, 4
        0,
        0,
        0,
        0,
        0,
        0x8d02_fffc, // loop: lw v0, -4(t0)
        0x0040_202a, // slt a0, v0, zero (immediate load consumer)
        0x0004_2880, // sll a1, a0, 2
        0x24a5_0010, // addiu a1, a1, 16
    ];
    payload.extend([0x24a5_0004; 6]); // addiu a1, a1, 4
    payload.extend([
        0x0105_3021, // addu a2, t0, a1
        0x8cc3_0000, // lw v1, 0(a2)
    ]);
    payload.resize(8 + WIDE_WORDS as usize - 2, 0);
    payload.extend([
        0x1509_ffd9, // bne t0, t1, loop
        0x2508_0004, // addiu t0, t0, 4
    ]);

    let mut machine = boot_payload_at(&payload, VirtualAddress(LOOP_PC.0 - 32));
    for (address, word) in [
        (DATA + 4, LOADED_WORD as u32),
        (WIDE_SECOND_DATA, WIDE_SECOND_WORD),
    ] {
        for (offset, byte) in word.to_be_bytes().into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(address + offset as u32), byte)
                .unwrap();
        }
    }
    // The first lap reads DATA, warming DATA + 4 for the taken edge.
    assert_eq!(machine.run(budget(8 + WIDE_WORDS)).retired, 8 + WIDE_WORDS);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);

    // Leave only the first two caller lines resident, including the next LW.
    for offset in [64, 96, 128] {
        let address = VirtualAddress(LOOP_PC.0 + offset);
        machine
            .icache
            .as_mut()
            .unwrap()
            .hit_invalidate(address, address.direct_physical(true).unwrap());
        assert_eq!(machine.cached_kernel_instruction(address), None);
    }
    assert_eq!(machine.cached_kernel_words(LOOP_PC, &mut [0; 16]), Some(()));
    machine
}

#[test]
fn native_wide_register_prefix_retires_a_signed_load_and_ten_register_writes() {
    let mut machine = boot_wide_lookup();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let now = machine.cpu.time.ticks();
    assert_eq!(
        machine.try_native_loop(&budget(100), 0, WIDE_BACKEDGE, &mut native),
        Some(11)
    );
    assert_eq!(reference.run(budget(11)).retired, 11);
    let stats = native.stats();
    assert_eq!(
        (
            stats.entries,
            stats.side_exits,
            stats.iterations,
            stats.retired
        ),
        (1, 1, 0, 11)
    );
    assert_eq!((stats.reads, stats.writes), (1, 0));
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, WIDE_LOAD_PC);
    assert_eq!(cpu.time.ticks(), now + 12); // eleven retirements and the LW-to-SLT interlock
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(2), Some(LOADED_WORD));
    assert_eq!(cpu.register(3), Some(0));
    assert_eq!(cpu.register(4), Some(1));
    assert_eq!(cpu.register(5), Some(44));
    assert_eq!(cpu.register(6), Some(cached_address(WIDE_SECOND_DATA).0));
    assert_eq!(machine.state_digest(), reference.state_digest());

    let load = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 1,
    };
    assert_eq!(machine.run_native(budget(1), &mut native), load);
    assert_eq!(reference.run(budget(1)), load);
    assert_eq!(
        machine.observe_cpu().register(3),
        Some(u64::from(WIDE_SECOND_WORD))
    );
    assert_eq!(
        (native.stats().reads, native.stats().reference_retired),
        (1, 1)
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_wide_register_prefix_declines_a_cold_first_load_before_retirement() {
    let mut machine = boot_wide_lookup();
    let source = PhysicalAddress(DATA + 4);
    machine
        .dcache
        .as_mut()
        .unwrap()
        .hit_mut(cached_address(source.0), source)
        .unwrap()
        .invalidate();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&budget(100), 0, WIDE_BACKEDGE, &mut native),
        None
    );
    let stats = native.stats();
    assert_eq!(
        (stats.data_guard, stats.entries, stats.retired, stats.reads),
        (1, 0, 0, 0)
    );
    assert_eq!(machine.state_digest(), reference.state_digest());

    let load = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 1,
    };
    assert_eq!(machine.run_native(budget(1), &mut native), load);
    assert_eq!(reference.run(budget(1)), load);
    assert_eq!(machine.observe_cpu().register(2), Some(LOADED_WORD));
    assert!(machine.cpu_stall.unwrap().pending > 1); // ordinary D-cache fill
    assert_eq!(
        (native.stats().reads, native.stats().reference_retired),
        (0, 1)
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}
