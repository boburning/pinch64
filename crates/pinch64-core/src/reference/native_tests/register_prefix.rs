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
            super::finish_backedge_wait(&mut machine, 48);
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
