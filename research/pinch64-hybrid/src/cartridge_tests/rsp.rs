// SPDX-License-Identifier: GPL-3.0-or-later

//! Start real SP tasks from the CPU after IPL3. Run them under the
//! same scheduler with the Rust RSP as a control. Only guest operations
//! write instructions, start transfers or read back the results.

mod regions;

use super::{
    CODE, CartridgeCpu, ExecutionExit, PhysicalAddress, STOP, boot, budget, stopped, until,
};

const BREAK: u32 = 0x0000_000d;

// t0 = SP memory, t1 = SP registers, t2 = SP PC, t3 = cached RDRAM.
pub(super) fn setup(imem: &[u32]) -> Vec<u32> {
    let mut cpu = vec![
        0x3c08_a400,
        0x3c09_a404,
        0x3c0a_a408,
        0x3c0b_8002,
        0xad40_0000, // PC = 0 while halted
        0xad20_001c, // clear the semaphore
    ];
    write(&mut cpu, 8, 0x1000, imem);
    cpu
}

pub(super) fn write(cpu: &mut Vec<u32>, base: u32, offset: u32, words: &[u32]) {
    for (i, &word) in words.iter().enumerate() {
        cpu.extend([
            0x3c0c_0000 | word >> 16,
            0x358c_0000 | word & 0xffff,
            0xac0c_0000 | base << 21 | (offset + 4 * i as u32),
        ]);
    }
}

pub(super) fn start(cpu: &mut Vec<u32>, single: bool) -> usize {
    // Clear HALT, BROKE, interrupt and interrupt-on-break. Set or clear SSTEP.
    cpu.push(if single { 0x240c_00cd } else { 0x240c_00ad });
    let issued = cpu.len();
    cpu.push(0xad2c_0010); // SW t4, SP_STATUS
    issued
}

pub(super) fn wait_for_halt(cpu: &mut Vec<u32>) {
    cpu.extend([
        0x8d2c_0010, // LW t4, SP_STATUS
        0x318d_0001, // ANDI t5, t4, HALT
        0x11a0_fffd, // BEQ t5, zero, wait
        0,
    ]);
}

fn pair(cpu: &[u32]) -> (CartridgeCpu, CartridgeCpu) {
    pair_at(cpu, CODE)
}

fn pair_at(cpu: &[u32], pc: u64) -> (CartridgeCpu, CartridgeCpu) {
    let mut m = boot(cpu);
    assert_eq!(m.run(until(pc)).exit, ExecutionExit::ReachedPc);
    let mut second = boot(cpu);
    second.restore(&m.snapshot());
    let rust = CartridgeCpu::request(m).unwrap();
    let c = CartridgeCpu::request_with_rsp(second).unwrap();
    assert_eq!((rust.rsp_retired(), c.rsp_retired()), (None, Some(0)));
    (rust, c)
}

// A continuous request with the Rust RSP and a cut after every CPU issue
// group with the C RSP. The digest includes both SP banks, PC, slot,
// registers, flags, accumulator, divider, DMA state and guest clocks.
fn compare(cpu: &[u32], words: u64) -> CartridgeCpu {
    let (mut rust, mut c) = pair(cpu);
    let run = rust.run(budget(10_000));
    assert_eq!(run, stopped(run.retired));
    let mut retired = 0;
    loop {
        let step = c.run(budget(1));
        if step.exit != ExecutionExit::BudgetExhausted {
            assert_eq!(step, stopped(0));
            break;
        }
        assert!(step.retired > 0);
        retired += step.retired;
        assert!(retired <= run.retired);
    }
    assert_eq!(retired, run.retired);
    assert_eq!(c.rsp_retired(), Some(words));
    assert_eq!(c.stats(), rust.stats());
    assert_eq!(c.observe_cpu(), rust.observe_cpu());
    assert_eq!(c.state_digest(), rust.state_digest());
    c
}

#[test]
fn a_semaphore_read_in_the_slot_keeps_the_link_and_target() {
    let mut cpu = setup(&[
        0x2401_1234,
        0x0c00_0004, // JAL 16, link 12
        0x4002_3800, // MFC0 r2, SP_SEMAPHORE (reference, sets it)
        0x2401_dead, // skipped
        0x4003_3800, // MFC0 r3, SP_SEMAPHORE (now 1)
        0xac02_0080,
        0xac03_0084,
        0xac1f_0088,
        0xac01_008c,
        BREAK,
    ]);
    let launch = start(&mut cpu, false);
    wait_for_halt(&mut cpu);
    cpu.extend([0x8d10_0080, 0x8d11_0084, 0x8d12_0088, 0x8d13_008c, STOP]);
    let c = compare(&cpu, 6);
    regions::check(&cpu, launch, &[0, 20], 6, &c);
    assert_eq!(&c.observe_cpu().registers()[16..=19], &[0, 1, 12, 0x1234]);
}

#[test]
fn a_refused_jump_in_either_slot_stays_at_the_fault() {
    const JAL: u32 = 0x0c00_0004;
    let fault = ExecutionExit::RspUnsupportedInstruction { pc: 4, word: JAL };
    for branch in [0x1000_0002, 0x1400_0002] {
        // BEQ and BNE zero, zero
        let mut cpu = setup(&[branch, JAL, BREAK, BREAK, BREAK]);
        let launch = start(&mut cpu, false);
        wait_for_halt(&mut cpu);
        cpu.push(STOP);
        let (mut rust, mut c) = pair(&cpu);
        let before = c.snapshot_bytes().unwrap();
        let run = rust.run(budget(10_000));
        assert_eq!(run.exit, fault);
        assert_eq!(c.run(budget(10_000)), run);
        assert_eq!(c.rsp_retired(), Some(1));
        let at_fault = rust.state_digest();
        assert_eq!(c.state_digest(), at_fault);
        // The reference step also refused the jump. A retry must leave
        // the pending slot, link register and both clocks unchanged.
        let retry = c.run(budget(1));
        assert_eq!((retry.retired, retry.exit), (0, fault));
        assert_eq!(c.rsp_retired(), Some(1));
        assert_eq!(c.state_digest(), at_fault);

        c.restore(&before).unwrap();
        let issued = c.run(until(CODE + launch as u64 * 4));
        assert_eq!(issued.exit, ExecutionExit::ReachedPc);
        assert!(c.set_rsp_region(Some(regions::prepare(&c, &[0, 4]))));
        let tail = c.run(budget(10_000));
        assert_eq!(
            (issued.retired + tail.retired, tail.exit),
            (run.retired, fault)
        );
        regions::counts(&c, 0, 1);
        assert_eq!(c.state_digest(), at_fault);
        assert_eq!(c.run(budget(1)), retry);
        regions::counts(&c, 0, 1);
        assert_eq!(c.state_digest(), at_fault);
    }
}

#[test]
fn dpc_read_and_break_interrupt_stay_with_devices() {
    let mut cpu = setup(&[
        0x4001_5000, // MFC0 r1, DPC_CURRENT
        0x4002_2000, // MFC0 r2, SP_STATUS
        0xac01_0080,
        0xac02_0084,
        BREAK,
    ]);
    cpu.extend([
        0x3c0d_a410,
        0x8db0_0008, // s0 = DPC_CURRENT before launch
        0x240c_012d,
        0xad2c_0010, // start with interrupt-on-break
    ]);
    let launch = cpu.len() - 1;
    wait_for_halt(&mut cpu);
    cpu.extend([
        0x3191_0063, // HALT, BROKE, SSTEP and interrupt-on-break
        0x8d12_0080,
        0x8d13_0084,
        0x3273_0063,
        0x3c0d_a430,
        0x8db4_0008,
        0x3294_0001, // SP in MI_INTR
        0x240c_0008,
        0xad2c_0010, // clear SP interrupt
        0x8db5_0008,
        0x32b5_0001,
        STOP,
    ]);
    // Only the stable SP read and the two stores ran in C.
    let c = compare(&cpu, 3);
    regions::check(&cpu, launch, &[0, 4], 3, &c);
    let state = c.observe_cpu();
    let current = state.registers()[16];
    assert_eq!(&state.registers()[17..=21], &[0x43, current, 0x40, 1, 0]);
}

#[test]
fn dma_replaces_the_next_instruction_and_publishes_its_result() {
    // A length of 7 moves one eight-byte beat. The RSP starts both
    // transfers. The C2 contract completes each before the next word.
    let mut cpu = setup(&[
        0x2401_1018,
        0x4081_0000, // MTC0 r1, SP_MEM_ADDR (IMEM + 24)
        0x3c02_0002,
        0x4082_0800, // MTC0 r2, SP_DRAM_ADDR (0x20000)
        0x2403_0007,
        0x4083_1000, // MTC0 r3, SP_RD_LEN
        0x2405_dead, // overwritten
        0xac00_0080, // overwritten
        0x4006_3000, // MFC0 r6, SP_DMA_BUSY
        0xac06_0084,
        0x2401_0080,
        0x4081_0000, // DMEM + 128
        0x2442_0010,
        0x4082_0800, // RDRAM + 0x20010
        0x4083_1800, // MTC0 r3, SP_WR_LEN
        BREAK,
    ]);
    write(&mut cpu, 11, 0, &[0x2405_2468, 0xac05_0080]); // load 0x2468, SW
    // SP DMA reads what the data cache has written back.
    cpu.push(0xbd79_0000); // CACHE Hit Writeback D, 0(t3)
    write(&mut cpu, 11, 16, &[u32::MAX; 2]);
    let launch = start(&mut cpu, false);
    wait_for_halt(&mut cpu);
    cpu.extend([
        0x8d70_0010, // LW s0, 16(t3)
        0x8d71_0014,
        0x8d32_0018, // LW s2, SP_DMA_BUSY
        0x8d13_1018, // LW s3, IMEM + 24
        STOP,
    ]);
    // Six MTC0 steps and BREAK. The seven stable SP registers can be
    // read in C, including the DMA_BUSY read after the transfer.
    let c = compare(&cpu, 9);
    regions::check(&cpu, launch, &[0, 8, 16, 24, 48], 3, &c);
    assert_eq!(
        &c.observe_cpu().registers()[16..=19],
        &[0x2468, 0, 0, 0x2405_2468]
    );
    assert_eq!(c.observe_word(PhysicalAddress(0x20010)), Some(0x2468));
    assert_eq!(c.observe_word(PhysicalAddress(0x20014)), Some(0));
}

#[test]
fn single_step_halts_before_resuming_interpretation() {
    let mut cpu = setup(&[
        0x4001_2000, // SSTEP MFC0 reads the sequential word index, 1
        0xac01_0080, // only this SW can run in C
        BREAK,
    ]);
    let launch = start(&mut cpu, true);
    wait_for_halt(&mut cpu);
    cpu.extend([0x3190_0023, 0x8d51_0000]); // SSTEP/BROKE/HALT, SP_PC
    start(&mut cpu, false);
    wait_for_halt(&mut cpu);
    cpu.extend([0x8d12_0080, 0x3193_0023, STOP]);
    let c = compare(&cpu, 1);
    regions::check(&cpu, launch, &[0, 4], 1, &c);
    assert_eq!(&c.observe_cpu().registers()[16..=19], &[0x21, 4, 1, 3]);
}

#[test]
fn vector_flags_and_divider_halves_cross_reference_steps() {
    // Same divider operands as rsp_reference and the standalone RSP test.
    // Split both the old output and the pending high input across semaphore
    // reads. An identical second VRCPL must consume only the low input.
    let mut cpu = setup(&[
        0xc801_2000, // LQV v1, 0(zero)
        0x3401_1357,
        0x48c1_0000, // CTC2 r1, VCO
        0x3401_2468,
        0x48c1_0800, // VCC
        0x3401_00a5,
        0x48c1_1000, // VCE
        0x4a81_00b0, // VRCP
        0x4006_3800,
        0x4a21_08b6, // VRSQH supplies 1 and reads 7
        0x4006_3800,
        0x4a41_38b1, // VRCPL with 0x0001_0002
        0xe802_2008, // SQV v2, 0x80(zero)
        0x4a41_38b1, // VRCPL with 2
        0xe802_2009, // SQV v2, 0x90(zero)
        0x4b40_00dd, // VSAW v3, low
        0xe803_200a,
        0x4a00_0032, // VRCPH reads the previous output
        0x4807_0000, // MFC2 r7, v0
        0xac07_00b0,
        0x4843_0000,
        0xac03_00b4, // CFC2 and SW
        0x4844_0800,
        0xac04_00b8,
        0x4845_1000,
        0xac05_00bc,
        BREAK,
    ]);
    write(&mut cpu, 8, 0, &[1, 0x0002_8000, 0x1234_ffff, 0xc000_0020]);
    let launch = start(&mut cpu, false);
    wait_for_halt(&mut cpu);
    cpu.extend([
        0x8d10_0080,
        0x9511_008e,
        0x9512_009e,
        0x8d13_00a4, // v2 and accumulator
        0x8d14_00b0,
        0x8d15_00b4,
        0x8d16_00b8,
        0x8d17_00bc,
        STOP,
    ]);
    let c = compare(&cpu, 24);
    // A slice cuts the 15-word tail seven words in. Without that
    // boundary the block cannot fit. Splitting it admits both parts.
    regions::check(&cpu, launch, &[0, 36, 44], 9, &c);
    regions::check(&cpu, launch, &[0, 36, 44, 72], 24, &c);
    assert_eq!(
        &c.observe_cpu().registers()[16..=23],
        &[
            0x09ac_0007,
            0x7fff,
            0xe000,
            0x0002_0002,
            0x3fff,
            0x1357,
            0x2468,
            0xa5
        ]
    );
}

#[test]
fn a_task_started_before_takeover_finishes_without_restarting() {
    let mut imem = vec![0x2401_0000]; // clear r1
    imem.extend([0x2421_0001; 256]); // add 1 per word
    imem.extend([0xac01_0080, BREAK]);
    let mut cpu = setup(&imem);
    start(&mut cpu, false);
    cpu.extend([0, 0, 0, 0, 0x8d50_0000]); // s0 = PC under the exact clock
    let at = CODE + 4 * cpu.len() as u64;
    cpu.push(0x8d51_0000); // s1 = PC at first fast issue
    wait_for_halt(&mut cpu);
    cpu.extend([0x8d12_0080, STOP]);
    let (mut rust, mut c) = pair_at(&cpu, at);
    assert!(c.running_rsp().is_none());
    let pending = c.snapshot_bytes().unwrap();
    let before = c.observe_cpu().register(16).unwrap();
    assert!(before > 0);
    let run = rust.run(budget(10_000));
    assert_eq!(run, stopped(run.retired));
    assert_eq!(c.run(budget(10_000)), run);
    let first = c.observe_cpu().register(17).unwrap();
    // The last exact stall may advance the RSP. At takeover the scheduler
    // starts with zero credit. Every remaining word except BREAK runs in C.
    assert!(first >= before && first < 4 * 257);
    assert_eq!(c.rsp_retired(), Some(258 - first / 4));
    assert_eq!(c.observe_cpu().register(18), Some(256));
    assert_eq!(c.state_digest(), rust.state_digest());

    // Supply an entry for every possible PC while still on the exact
    // clock. No part of the running task may be issued twice.
    c.restore(&pending).unwrap();
    let entries: Vec<_> = (0..258).map(|i| 4 * i).collect();
    assert!(c.set_rsp_region(Some(regions::prepare(&c, &entries))));
    assert_eq!(c.takeover(), None);
    regions::counts(&c, 0, 0);
    assert_eq!(c.run(budget(10_000)), run);
    regions::counts(&c, 0, 258 - first / 4);
    assert_eq!(c.state_digest(), rust.state_digest());
}

#[test]
fn sp_pc_samples_track_whole_words_across_cpu_cuts() {
    // A halted RSP starts without credit at CLR_HALT. Each ADDIU
    // advances PC by four. Three half ticks buy one word, retaining
    // the fraction across both CPU requests and device synchronizations.
    let mut cpu = setup(&[0x2421_0001; 512]);
    let launch = start(&mut cpu, false);
    let gaps = [0, 1, 2, 4, 3, 7, 1, 1, 1, 2, 2, 2];
    for gap in gaps {
        cpu.extend(std::iter::repeat_n(0, gap));
        cpu.push(0x8d50_0000); // LW s0, SP_PC
    }
    cpu.push(STOP);
    let (mut rust, mut c) = pair(&cpu);
    let issue = CODE + 4 * launch as u64;
    assert_eq!(c.run(until(issue)).exit, ExecutionExit::ReachedPc);
    assert_eq!(c.rsp_retired(), Some(0));
    let start = c.observe_cpu().time.ticks();
    assert_eq!(c.run(budget(1)).retired, 1);
    let mut phases = 0;
    for gap in gaps {
        assert_eq!(c.run(budget(gap as u64)).retired, gap as u64);
        let elapsed = c.observe_cpu().time.ticks() - start;
        let due = 2 * elapsed / 3;
        phases |= 1 << (elapsed % 3);
        assert!(due < 512);
        assert_eq!(c.run(budget(1)).retired, 1);
        assert_eq!(c.observe_cpu().register(16), Some(4 * due));
        assert_eq!(
            c.rsp_retired(),
            Some(2 * (c.observe_cpu().time.ticks() - start) / 3)
        );
    }
    assert_eq!(phases, 7);
    assert_eq!(c.run(budget(1)), stopped(0));
    assert_eq!(rust.run(budget(10_000)), stopped(cpu.len() as u64 - 1));
    assert_eq!(c.state_digest(), rust.state_digest());
}
