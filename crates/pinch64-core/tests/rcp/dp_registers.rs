// SPDX-License-Identifier: GPL-3.0-or-later

//! RDP command interface (DPC) registers, command DMA and the MI DP interrupt.
//!
//! Expectations come from N64brew "Reality Display Processor/Interface" rev. 5765
//! (<https://n64brew.dev/wiki/Reality_Display_Processor/Interface?oldid=5765>):
//! START latches a pending start, END starts it or extends the last transfer,
//! CURRENT equals END after a transfer, FREEZE suspends the DMA but still
//! updates the pending bits, and PIPE_BUSY spans from the DMA start to SYNC_FULL.
//! The pinned nemu64-test RDP cases
//! (<https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/rdp/mod.rs>)
//! settle what that page leaves open: a START written while START_VALID is
//! ignored, END under FREEZE still starts the pending transfer, a started
//! transfer reads CBUF_READY | PIPE_BUSY | START_GCLK, and after SYNC_FULL only
//! CBUF_READY (plus XBUS when selected) remains.
//! Command lengths come from "Reality Display Processor/Commands" rev. 5947, and
//! the DP interrupt is MI source 5 with ClearDP at MI_MODE bit 11
//! (<https://n64brew.dev/wiki/MIPS_Interface?oldid=5753>).
//!
//! Commands that access RDRAM need a host renderer; most tests attach one that
//! writes nothing, so only the interface behavior is under test.

use pinch64_core::{
    Access, Accessory, CartridgeImage, ControllerState, ExecutionExit, HIDDEN_RDRAM_POWER_ON,
    Machine, PhysicalAddress, RDP_TMEM_BYTES, RdpCapture, RdpCompletion, RdpCompletionError,
    RdpHiddenWrite, RdpOutput, RdpWrite, RunReport, RunRequest, TestWriteError, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);

// Register numbers used by the programs.
const T0: u32 = 8; // RDRAM (KSEG1)
const T1: u32 = 9; // DPC registers
const T2: u32 = 10; // MI registers
const T3: u32 = 11; // scratch value
const SP_DMEM: u32 = 12;

const STATUS_FREEZE: u32 = 1 << 1;
const STATUS_FLUSH: u32 = 1 << 2;
const STATUS_START_GCLK: u32 = 1 << 3;
const STATUS_PIPE_BUSY: u32 = 1 << 5;
const STATUS_CMD_BUSY: u32 = 1 << 6;
const STATUS_CBUF_READY: u32 = 1 << 7;
const STATUS_DMA_BUSY: u32 = 1 << 8;
/// A started transfer before SYNC_FULL (nemu64-test StatusFlagsDuringRun).
const STATUS_RUNNING: u32 = STATUS_CBUF_READY | STATUS_PIPE_BUSY | STATUS_START_GCLK;
const STATUS_END_PENDING: u32 = 1 << 9;
const STATUS_START_PENDING: u32 = 1 << 10;

/// A small program builder. Loads place their result in successive result
/// registers starting at r16 so the test can inspect them afterwards.
#[derive(Default)]
struct Program {
    words: Vec<u32>,
    next_result: u32,
}

impl Program {
    fn new() -> Self {
        let mut program = Self {
            words: Vec::new(),
            next_result: 16,
        };
        program.lui(T0, 0xa000);
        program.lui(T1, 0xa410);
        program.lui(T2, 0xa430);
        program.lui(SP_DMEM, 0xa400);
        program
    }

    fn lui(&mut self, rt: u32, imm: u16) {
        self.words.push(0x3c00_0000 | rt << 16 | u32::from(imm));
    }

    fn li(&mut self, rt: u32, value: u32) {
        self.lui(rt, (value >> 16) as u16);
        self.words
            .push(0x3400_0000 | rt << 21 | rt << 16 | (value & 0xffff));
    }

    fn sw(&mut self, rt: u32, offset: u16, base: u32) {
        self.words
            .push(0xac00_0000 | base << 21 | rt << 16 | u32::from(offset));
    }

    fn store(&mut self, base: u32, offset: u16, value: u32) {
        self.li(T3, value);
        self.sw(T3, offset, base);
    }

    /// Store 64-bit command doublewords at an RDRAM or DMEM offset.
    fn commands(&mut self, base: u32, offset: u16, commands: &[[u32; 2]]) {
        for (index, [high, low]) in commands.iter().enumerate() {
            let at = offset + index as u16 * 8;
            self.store(base, at, *high);
            self.store(base, at + 4, *low);
        }
    }

    /// Load a word into the next result register and return that register.
    fn lw(&mut self, base: u32, offset: u16) -> u8 {
        let rt = self.next_result;
        self.next_result += 1;
        self.words
            .push(0x8c00_0000 | base << 21 | rt << 16 | u32::from(offset));
        rt as u8
    }

    /// Poll MI_INTR until the DP interrupt is raised. Each command occupies
    /// the DPC for a few ticks, so a SyncFull's interrupt follows its store.
    fn wait_for_dp(&mut self) {
        self.words.extend([
            0x8c00_0000 | T2 << 21 | T3 << 16 | 0x08, // loop: lw t3, MI_INTR
            0x3000_0020 | T3 << 21 | T3 << 16,        // andi t3, t3, DP
            0x1000_fffd | T3 << 21,                   // beq t3, zero, loop
            0,
        ]);
    }

    /// mfc0 into the next result register from Cause.
    fn cause(&mut self) -> u8 {
        let rt = self.next_result;
        self.next_result += 1;
        self.words.push(0x4000_6800 | rt << 16);
        rt as u8
    }

    /// A machine whose host renderer completes RDRAM-accessing submissions.
    fn machine(&self) -> Machine {
        let mut machine = self.unrendered_machine();
        assert!(machine.set_rdp_output(RdpOutput::Host));
        machine
    }

    /// A machine with no RDP renderer attached.
    fn unrendered_machine(&self) -> Machine {
        let mut image = vec![0; 0x1000];
        image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        image.extend(self.words.iter().flat_map(|word| word.to_be_bytes()));
        Machine::load_cartridge_test_program(CartridgeImage::from_bytes(image).unwrap(), ENTRY)
            .unwrap()
    }
}

fn run_once(machine: &mut Machine, budget: usize) -> RunReport {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget: budget as u64,
        event_at: None,
    })
}

/// Runs `budget` instructions, completing each pending submission with no
/// RDRAM writes, and reports the final exit with the total retired.
fn run(machine: &mut Machine, budget: usize) -> RunReport {
    let mut retired = 0;
    loop {
        let report = run_once(machine, budget - retired as usize);
        retired += report.retired;
        if report.exit != ExecutionExit::RdpOutputPending {
            return RunReport {
                exit: report.exit,
                retired,
            };
        }
        machine.complete_rdp(&[]).unwrap();
    }
}

/// Run to the end of `program`, through any polling loops it contains.
fn retire_all(machine: &mut Machine, program: &Program) {
    let end = VirtualAddress(ENTRY.0 + 4 * program.words.len() as u64);
    loop {
        let report = machine.run(RunRequest {
            stop_at: Some(end),
            instruction_budget: 100_000,
            event_at: None,
        });
        match report.exit {
            ExecutionExit::RdpOutputPending => machine.complete_rdp(&[]).unwrap(),
            ExecutionExit::ReachedPc => return,
            exit => panic!("{exit:?} after {} instructions", report.retired),
        }
    }
}

fn reg(machine: &Machine, register: u8) -> u32 {
    machine.observe_cpu().register(register).unwrap() as u32
}

const SET_FILL_COLOR: [u32; 2] = [0x3700_0000, 0x1234_5678];
const FILL_RECTANGLE: [u32; 2] = [0x3605_0028, 0x0000_0000];
const TEXTURE_RECTANGLE: [[u32; 2]; 2] = [[0x2400_0028, 0x0100_0000], [0x0000_0000, 0x0400_0400]];
const SYNC_FULL: [u32; 2] = [0x2900_0000, 0x0000_0000];

fn command(doublewords: &[[u32; 2]]) -> Box<[u32]> {
    doublewords.iter().flatten().copied().collect()
}

#[test]
fn end_write_runs_the_pending_transfer_and_sync_full_raises_dp() {
    let mut p = Program::new();
    p.commands(
        T0,
        0x1000,
        &[
            SET_FILL_COLOR,
            FILL_RECTANGLE,
            TEXTURE_RECTANGLE[0],
            TEXTURE_RECTANGLE[1],
            SYNC_FULL,
        ],
    );
    p.store(T1, 0x00, 0x1000); // DPC_START
    let pending_status = p.lw(T1, 0x0c);
    let pending_current = p.lw(T1, 0x08);
    p.store(T1, 0x04, 0x1028); // DPC_END: five doublewords
    p.wait_for_dp();
    let start = p.lw(T1, 0x00);
    let end = p.lw(T1, 0x04);
    let current = p.lw(T1, 0x08);
    let status = p.lw(T1, 0x2c); // DPC_STATUS through the first 0x20 mirror
    let mi_intr = p.lw(T2, 0x08);
    p.store(T2, 0x00, 0x800); // MI_MODE ClearDP
    let cleared = p.lw(T2, 0x08);

    let mut machine = p.machine();
    retire_all(&mut machine, &p);
    assert_eq!(
        reg(&machine, pending_status),
        STATUS_CBUF_READY | STATUS_START_PENDING
    );
    assert_eq!(reg(&machine, pending_current), 0);
    assert_eq!(reg(&machine, start), 0x1000);
    assert_eq!(reg(&machine, end), 0x1028);
    assert_eq!(reg(&machine, current), 0x1028);
    // SYNC_FULL ended PIPE_BUSY and START_GCLK; nothing is pending.
    assert_eq!(reg(&machine, status), STATUS_CBUF_READY);
    assert_eq!(reg(&machine, mi_intr), 1 << 5);
    assert_eq!(reg(&machine, cleared), 0);

    let digest = machine.state_digest();
    assert_eq!(
        machine.take_rdp_commands(),
        Some(RdpCapture {
            commands: [
                command(&[SET_FILL_COLOR]),
                command(&[FILL_RECTANGLE]),
                command(&TEXTURE_RECTANGLE),
                command(&[SYNC_FULL]),
            ]
            .into_iter()
            .collect(),
            submission_boundaries: Vec::new(),
            incomplete: false,
        })
    );
    assert_eq!(machine.state_digest(), digest, "draining is host-only");
    assert_eq!(machine.take_rdp_commands(), Some(RdpCapture::default()));
}

#[test]
fn a_command_crossing_end_waits_for_an_incremental_end_and_survives_restore() {
    let mut p = Program::new();
    p.commands(T0, 0x2000, &[TEXTURE_RECTANGLE[0], TEXTURE_RECTANGLE[1]]);
    p.store(T1, 0x00, 0x2000);
    p.store(T1, 0x04, 0x2008); // only the first half of the rectangle
    let split = p.words.len();
    let current = p.lw(T1, 0x08);
    let status = p.lw(T1, 0x0c);
    p.store(T1, 0x04, 0x2010); // no START pending: extends the last transfer
    let resumed = p.lw(T1, 0x08);
    let resumed_status = p.lw(T1, 0x0c);

    let mut machine = p.machine();
    assert_eq!(run(&mut machine, split).retired, split as u64);
    // The half-fetched command is not yet delivered to the host.
    assert_eq!(machine.take_rdp_commands(), Some(RdpCapture::default()));
    let saved = machine.snapshot();
    let mut terminal = None;
    for _ in 0..2 {
        let remaining = p.words.len() - split;
        assert_eq!(run(&mut machine, remaining).retired, remaining as u64);
        // Fetched doublewords reach CURRENT 56 ticks after a fetch begins
        // (dp/intake.rs), so both reads still see START, with the fetch
        // in flight.
        assert_eq!(reg(&machine, current), 0x2000);
        assert_eq!(reg(&machine, status), STATUS_RUNNING | STATUS_DMA_BUSY);
        assert_eq!(reg(&machine, resumed), 0x2000);
        assert_eq!(
            reg(&machine, resumed_status),
            STATUS_RUNNING | STATUS_DMA_BUSY
        );
        assert_eq!(
            machine.take_rdp_commands().unwrap().commands,
            [command(&TEXTURE_RECTANGLE)].into_iter().collect()
        );
        let digest = machine.state_digest();
        assert_eq!(*terminal.get_or_insert(digest), digest);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&saved);
    }
}

#[test]
fn freeze_defers_the_fetch_of_a_transfer_that_end_still_starts() {
    // nemu64-test StartIsValidFlag: END under FREEZE clears START_VALID without
    // setting END_VALID. The commands wait for CLR_FREEZE.
    let mut p = Program::new();
    p.commands(T0, 0x3000, &[SET_FILL_COLOR, SYNC_FULL]);
    p.store(T1, 0x0c, 0x3c0 | 1 << 3); // clear all counters, SET_FREEZE
    p.store(T1, 0x00, 0x3000);
    p.store(T1, 0x04, 0x3010);
    let frozen_start = p.lw(T1, 0x00);
    let frozen_end = p.lw(T1, 0x04);
    let frozen_intr = p.lw(T2, 0x08);
    p.store(T1, 0x0c, 1 << 2); // CLR_FREEZE
    p.wait_for_dp();
    let status = p.lw(T1, 0x0c);
    let current = p.lw(T1, 0x08);
    let intr = p.lw(T2, 0x08);

    let mut machine = p.machine();
    retire_all(&mut machine, &p);
    assert_eq!(reg(&machine, frozen_start), 0x3000);
    assert_eq!(reg(&machine, frozen_end), 0x3010);
    assert_eq!(reg(&machine, frozen_intr), 0);
    assert_eq!(reg(&machine, status), STATUS_CBUF_READY);
    assert_eq!(reg(&machine, current), 0x3010);
    assert_eq!(reg(&machine, intr), 1 << 5);
    assert_eq!(
        machine.take_rdp_commands().unwrap().commands,
        [command(&[SET_FILL_COLOR]), command(&[SYNC_FULL])]
            .into_iter()
            .collect()
    );
}

#[test]
fn reads_stop_while_an_end_waits_behind_a_frozen_transfer() {
    // Hardware may fetch ahead of a frozen RDP (nemu64-test's FREEZE TODO) and
    // so may already have promoted the waiting transfer: CURRENT and the
    // pending bits are not qualified there.
    for offset in [0x08, 0x0c, 0x28, 0x2c] {
        let mut p = Program::new();
        p.commands(T0, 0x3000, &[SET_FILL_COLOR, SYNC_FULL]);
        p.store(T1, 0x0c, 1 << 3); // SET_FREEZE
        p.store(T1, 0x00, 0x3000);
        p.store(T1, 0x04, 0x3008);
        p.store(T1, 0x00, 0x3008);
        p.store(T1, 0x04, 0x3010); // waits behind the held command
        p.lw(T1, offset);
        let mut machine = p.machine();
        retire_all_but_last(&mut machine, p.words.len() - 1);
        let digest = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a410_0000 | u64::from(offset)),
                    access: Access::Load,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), digest, "no effect before the stop");
    }
}

#[test]
fn reads_report_a_frozen_transfer_without_fetch_progress() {
    // FREEZE stays set and nothing is fetched, so CURRENT stays at START and
    // DMA_BUSY and the buffer-busy bit read clear, as in the pinned ares RDP.
    // PIPE_BUSY | START_GCLK extrapolate nemu64-test StatusFlagsDuringRun,
    // which runs without FREEZE; ares sets them only on release. Both mirrors
    // read the same value, and releasing FREEZE then runs the held commands.
    let mut p = Program::new();
    p.commands(T0, 0x3000, &[SET_FILL_COLOR, SYNC_FULL]);
    p.store(T1, 0x0c, 1 << 3); // SET_FREEZE
    p.store(T1, 0x00, 0x3000);
    p.store(T1, 0x04, 0x3010);
    let held = p.lw(T1, 0x0c);
    let mirror = p.lw(T1, 0x2c);
    let held_current = p.lw(T1, 0x08);
    let current_mirror = p.lw(T1, 0x28);
    p.store(T1, 0x00, 0x3010); // a second START waits behind the hold
    let pending = p.lw(T1, 0x0c);
    p.store(T1, 0x0c, 1 << 2); // CLR_FREEZE
    p.wait_for_dp();
    let released = p.lw(T1, 0x0c);
    let current = p.lw(T1, 0x08);

    let mut machine = p.machine();
    retire_all(&mut machine, &p);
    assert_eq!(reg(&machine, held), STATUS_FREEZE | STATUS_RUNNING);
    assert_eq!(reg(&machine, mirror), STATUS_FREEZE | STATUS_RUNNING);
    assert_eq!(reg(&machine, held_current), 0x3000);
    assert_eq!(reg(&machine, current_mirror), 0x3000);
    assert_eq!(
        reg(&machine, pending),
        STATUS_FREEZE | STATUS_RUNNING | STATUS_START_PENDING
    );
    assert_eq!(
        reg(&machine, released),
        STATUS_CBUF_READY | STATUS_START_PENDING
    );
    assert_eq!(reg(&machine, current), 0x3010);
    assert_eq!(
        machine.take_rdp_commands().unwrap().commands,
        [command(&[SET_FILL_COLOR]), command(&[SYNC_FULL])]
            .into_iter()
            .collect()
    );
}

#[test]
fn writes_that_depend_on_frozen_fetch_progress_stop_before_effects() {
    // How far hardware fetches a held transfer is not qualified, so writes whose
    // outcome depends on it stop.
    let held = |p: &mut Program| {
        p.commands(T0, 0x1000, &[SET_FILL_COLOR, SET_FILL_COLOR]);
        p.store(T1, 0x0c, 1 << 3); // SET_FREEZE
        p.store(T1, 0x00, 0x1000);
        p.store(T1, 0x04, 0x1010);
    };
    // A START while a second transfer waits: latched if the held one was fetched.
    let mut third_start = Program::new();
    held(&mut third_start);
    third_start.store(T1, 0x00, 0x2000);
    third_start.store(T1, 0x04, 0x2008);
    third_start.store(T1, 0x00, 0x3000);
    assert_unsupported_store(&third_start, 0xffff_ffff_a410_0000);

    // Shrinking the held end may fall below a fetched-ahead CURRENT.
    let mut shrink = Program::new();
    held(&mut shrink);
    shrink.store(T1, 0x04, 0x1008);
    assert_unsupported_store(&shrink, 0xffff_ffff_a410_0004);

    // The held commands may already come from the old source.
    let mut source = Program::new();
    held(&mut source);
    source.store(T1, 0x0c, 1 << 1); // SET_XBUS
    assert_unsupported_store(&source, 0xffff_ffff_a410_000c);

    // Also when the same write releases FREEZE: the commands were held before it.
    let mut release = Program::new();
    held(&mut release);
    release.store(T1, 0x0c, 1 << 2 | 1 << 1); // CLR_FREEZE, SET_XBUS
    assert_unsupported_store(&release, 0xffff_ffff_a410_000c);

    // Lowering the END of the waiting transfer: hardware may already run it.
    let mut pending_shrink = Program::new();
    held(&mut pending_shrink);
    pending_shrink.store(T1, 0x00, 0x2000);
    pending_shrink.store(T1, 0x04, 0x2010);
    pending_shrink.store(T1, 0x04, 0x2008);
    assert_unsupported_store(&pending_shrink, 0xffff_ffff_a410_0004);

    // Writes with one outcome under either reading are accepted: an XBUS
    // change with nothing held, the held END rewritten unchanged, and the
    // waiting END extended and rewritten unchanged.
    let mut accepted = Program::new();
    accepted.commands(T0, 0x1000, &[SET_FILL_COLOR, SET_FILL_COLOR]);
    accepted.commands(T0, 0x2000, &[SET_FILL_COLOR, SYNC_FULL]);
    accepted.store(T1, 0x0c, 1 << 3); // SET_FREEZE
    accepted.store(T1, 0x0c, 1 << 1); // SET_XBUS, nothing held
    accepted.store(T1, 0x0c, 1); // CLR_XBUS
    accepted.store(T1, 0x00, 0x1000);
    accepted.store(T1, 0x04, 0x1010);
    accepted.store(T1, 0x04, 0x1010); // the held END, unchanged
    accepted.store(T1, 0x00, 0x2000);
    accepted.store(T1, 0x04, 0x2008);
    accepted.store(T1, 0x04, 0x2010); // the waiting END, extended
    accepted.store(T1, 0x04, 0x2010); // and rewritten unchanged
    accepted.store(T1, 0x0c, 1 << 2); // CLR_FREEZE
    accepted.wait_for_dp();
    let status = accepted.lw(T1, 0x0c);
    let current = accepted.lw(T1, 0x08);
    let mut machine = accepted.machine();
    retire_all(&mut machine, &accepted);
    assert_eq!(reg(&machine, status), STATUS_CBUF_READY);
    assert_eq!(reg(&machine, current), 0x2010);
    assert_eq!(machine.take_rdp_commands().unwrap().commands.len(), 4);
}

#[test]
fn flush_is_part_of_the_state_and_leaves_reset() {
    // One program stores a DPC_STATUS value the host seeds in RDRAM, so the two
    // machines differ only in the DPC once the seed is reset.
    let mut p = Program::new();
    let value = p.lw(T0, 0x100);
    p.sw(u32::from(value), 0x0c, T1);
    p.li(u32::from(value), 0); // the seed must not stay in a register either
    let run_with = |seed: u8| {
        let mut machine = p.unrendered_machine();
        machine
            .record_test_write(PhysicalAddress(0x103), seed)
            .unwrap();
        retire_all(&mut machine, &p);
        machine
            .record_test_write(PhysicalAddress(0x103), 0)
            .unwrap();
        machine
    };
    let mut flushed = run_with(1 << 5); // SET_FLUSH
    let mut idle = run_with(0);
    assert_ne!(flushed.state_digest(), idle.state_digest());
    // Beside FREEZE, which already leaves reset, FLUSH still changes the digest.
    let frozen = run_with(1 << 3);
    assert_ne!(
        run_with(1 << 5 | 1 << 3).state_digest(),
        frozen.state_digest()
    );
    assert!(!flushed.set_rdp_output(RdpOutput::Host), "FLUSH left reset");
    assert!(idle.set_rdp_output(RdpOutput::Host));
}

#[test]
fn a_start_written_while_one_is_pending_is_ignored() {
    // nemu64-test StartIsValidFlag, run with START 0x1238 and 0 under FREEZE.
    for start in [0x1238, 0] {
        let mut p = Program::new();
        let current_before = p.lw(T1, 0x08);
        p.store(T1, 0x0c, 1 << 3); // SET_FREEZE
        p.store(T1, 0x00, start);
        let status1 = p.lw(T1, 0x0c);
        let start1 = p.lw(T1, 0x00);
        p.store(T1, 0x00, 0x0012_3450);
        let status2 = p.lw(T1, 0x0c);
        let start2 = p.lw(T1, 0x00);
        let current2 = p.lw(T1, 0x08);
        p.store(T1, 0x04, start);
        let status3 = p.lw(T1, 0x0c);
        let start3 = p.lw(T1, 0x00);
        let current3 = p.lw(T1, 0x08);
        p.store(T1, 0x0c, 1 << 2); // CLR_FREEZE

        let mut machine = p.machine();
        retire_all(&mut machine, &p);
        let pending = STATUS_START_PENDING | STATUS_END_PENDING;
        assert_eq!(reg(&machine, status1) & pending, STATUS_START_PENDING);
        assert_eq!(reg(&machine, start1), start);
        assert_eq!(reg(&machine, status2) & pending, STATUS_START_PENDING);
        assert_eq!(reg(&machine, start2), start, "the second START is ignored");
        assert_eq!(reg(&machine, current2), reg(&machine, current_before));
        assert_eq!(reg(&machine, status3) & pending, 0);
        assert_eq!(reg(&machine, start3), start);
        assert_eq!(reg(&machine, current3), start);
    }
}

#[test]
fn start_and_end_mask_their_addresses_under_freeze() {
    // nemu64-test StartAndEndMasking: each START = END pair is an empty
    // transfer. One program per value keeps the earlier pairs in its history.
    let values = [0xfff, 0xff_ffff, 0x12ff_ffff, 0x1280_0000, 0xffff_ffff, 0];
    for count in 1..=values.len() {
        let mut p = Program::new();
        p.store(T1, 0x0c, 1 << 3); // SET_FREEZE
        for &value in &values[..count] {
            p.store(T1, 0x00, value);
            p.store(T1, 0x04, value);
        }
        let reads = [p.lw(T1, 0x00), p.lw(T1, 0x08), p.lw(T1, 0x04)];
        p.store(T1, 0x0c, 1 << 2); // CLR_FREEZE
        let status = p.lw(T1, 0x0c);

        let mut machine = p.machine();
        retire_all(&mut machine, &p);
        let value = values[count - 1];
        for register in reads {
            assert_eq!(reg(&machine, register), value & 0x00ff_fff8, "{value:#x}");
        }
        assert_eq!(reg(&machine, status), STATUS_RUNNING);
    }
}

#[test]
fn flush_is_a_status_flag_that_its_write_bits_set_and_clear() {
    // Interface rev. 5765: write bit 5 sets FLUSH, bit 4 clears it, and status
    // bit 2 reads it. On an idle DPC nothing is left for it to discard.
    let mut p = Program::new();
    p.commands(T0, 0x1000, &[SYNC_FULL]);
    p.store(T1, 0x0c, 1 << 5 | 1 << 3); // SET_FLUSH, SET_FREEZE
    let flushed = p.lw(T1, 0x0c);
    p.store(T1, 0x0c, 1 << 4 | 1 << 2); // CLR_FLUSH, CLR_FREEZE
    let cleared = p.lw(T1, 0x0c);
    p.store(T1, 0x00, 0x1000);
    p.store(T1, 0x04, 0x1008);
    p.wait_for_dp();
    let ran = p.lw(T1, 0x0c);
    let current = p.lw(T1, 0x08);

    let mut machine = p.machine();
    retire_all(&mut machine, &p);
    assert_eq!(
        reg(&machine, flushed),
        STATUS_CBUF_READY | STATUS_FLUSH | STATUS_FREEZE
    );
    assert_eq!(reg(&machine, cleared), STATUS_CBUF_READY);
    assert_eq!(reg(&machine, ran), STATUS_CBUF_READY);
    assert_eq!(reg(&machine, current), 0x1008);
}

#[test]
fn xbus_fetches_commands_from_dmem() {
    let mut p = Program::new();
    p.commands(SP_DMEM, 0x0100, &[FILL_RECTANGLE, SYNC_FULL]);
    // Different RDRAM contents at the same offsets show which source was read.
    p.commands(T0, 0x0100, &[SET_FILL_COLOR, SET_FILL_COLOR]);
    p.store(T1, 0x0c, 1 << 1); // SET_XBUS
    p.store(T1, 0x00, 0x0100);
    p.store(T1, 0x04, 0x0110);
    p.wait_for_dp();
    let status = p.lw(T1, 0x0c);

    let mut machine = p.machine();
    retire_all(&mut machine, &p);
    assert_eq!(reg(&machine, status), STATUS_CBUF_READY | 1);
    assert_eq!(
        machine.take_rdp_commands().unwrap().commands,
        [command(&[FILL_RECTANGLE]), command(&[SYNC_FULL])]
            .into_iter()
            .collect()
    );
}

#[test]
fn sync_full_reaches_cause_ip2_only_through_the_mi_mask() {
    let mut p = Program::new();
    p.commands(T0, 0x0400, &[SYNC_FULL]);
    p.store(T1, 0x00, 0x0400);
    p.store(T1, 0x04, 0x0408);
    p.wait_for_dp();
    let masked = p.cause();
    p.store(T2, 0x0c, 2 << 10); // MI_MASK set DP
    let unmasked = p.cause();
    p.store(T2, 0x00, 0x800); // ClearDP
    let cleared = p.cause();

    let mut machine = p.machine();
    retire_all(&mut machine, &p);
    assert_eq!(reg(&machine, masked) & 0x400, 0);
    assert_eq!(reg(&machine, unmasked) & 0x400, 0x400);
    assert_eq!(reg(&machine, cleared) & 0x400, 0);
}

fn assert_unsupported_store(p: &Program, address: u64) {
    assert_unsupported_store_on(p.machine(), p, address);
}

fn assert_unsupported_store_on(mut machine: Machine, p: &Program, address: u64) {
    let before_budget = p.words.len() - 1;
    retire_all_but_last(&mut machine, before_budget);
    machine.take_rdp_commands();
    let digest = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(address),
                access: Access::Store,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), digest, "no effect before the stop");
    assert_eq!(machine.take_rdp_commands(), Some(RdpCapture::default()));
}

fn retire_all_but_last(machine: &mut Machine, budget: usize) {
    assert_eq!(run(machine, budget).retired, budget as u64);
}

#[test]
fn unqualified_controls_and_out_of_range_transfers_stop_before_effects() {
    // What FLUSH does is not qualified: it is held only by an idle DPC, and
    // START and END writes stop while it is set.
    let mut flush_start = Program::new();
    flush_start.store(T1, 0x0c, 1 << 5); // SET_FLUSH
    flush_start.store(T1, 0x00, 0x1000);
    assert_unsupported_store(&flush_start, 0xffff_ffff_a410_0000);

    let mut flush_latched = Program::new();
    flush_latched.store(T1, 0x00, 0x1000);
    flush_latched.store(T1, 0x0c, 1 << 5);
    assert_unsupported_store(&flush_latched, 0xffff_ffff_a410_000c);

    let mut flush_busy = Program::new();
    flush_busy.commands(T0, 0x1000, &[SET_FILL_COLOR]);
    flush_busy.store(T1, 0x00, 0x1000);
    flush_busy.store(T1, 0x04, 0x1008); // PIPE_BUSY until a SYNC_FULL
    flush_busy.store(T1, 0x0c, 1 << 5);
    assert_unsupported_store(&flush_busy, 0xffff_ffff_a410_000c);

    // After a SYNC_FULL (PIPE_BUSY clear), a frozen extension leaves commands
    // unfetched.
    let mut flush_held = Program::new();
    flush_held.commands(T0, 0x1000, &[SYNC_FULL, SET_FILL_COLOR]);
    flush_held.store(T1, 0x00, 0x1000);
    flush_held.store(T1, 0x04, 0x1008);
    flush_held.store(T1, 0x0c, 1 << 3); // SET_FREEZE
    flush_held.store(T1, 0x04, 0x1010);
    flush_held.store(T1, 0x0c, 1 << 5);
    assert_unsupported_store(&flush_held, 0xffff_ffff_a410_000c);

    // A flush might discard the fetched half of an unfinished command. Its
    // words set PIPE_BUSY again after the SYNC_FULL.
    let mut flush_partial = Program::new();
    flush_partial.commands(T0, 0x2000, &[SYNC_FULL, TEXTURE_RECTANGLE[0]]);
    flush_partial.store(T1, 0x00, 0x2000);
    flush_partial.store(T1, 0x04, 0x2010);
    flush_partial.store(T1, 0x0c, 1 << 5);
    assert_unsupported_store(&flush_partial, 0xffff_ffff_a410_000c);

    let mut flush_both = Program::new();
    flush_both.store(T1, 0x0c, 0b11_0000);
    assert_unsupported_store(&flush_both, 0xffff_ffff_a410_000c);

    // Setting and clearing FREEZE together is undocumented.
    let mut both = Program::new();
    both.store(T1, 0x0c, 0b1100);
    assert_unsupported_store(&both, 0xffff_ffff_a410_000c);

    // A transfer reaching past the 4 MiB cartridge-profile RDRAM.
    let mut outside = Program::new();
    outside.store(T1, 0x00, 0x003f_fff8);
    outside.store(T1, 0x04, 0x0040_0008);
    assert_unsupported_store(&outside, 0xffff_ffff_a410_0004);

    // Writes to the busy counters remain unqualified.
    for address in [0x14, 0x18, 0x1c] {
        let mut counter = Program::new();
        counter.store(T1, address, 1);
        assert_unsupported_store(&counter, 0xffff_ffff_a410_0000 + u64::from(address));
    }
}

#[test]
fn an_empty_transfer_started_under_freeze_reads_as_running() {
    // Interface rev. 5765: START = END is a valid zero-byte transfer. END starts
    // it even under FREEZE (nemu64-test StartIsValidFlag); CURRENT equals END.
    let mut p = Program::new();
    p.commands(T0, 0x2000, &[SYNC_FULL]);
    p.store(T1, 0x0c, 1 << 3); // SET_FREEZE
    p.store(T1, 0x00, 0x1000);
    p.store(T1, 0x04, 0x1000);
    p.store(T1, 0x0c, 1 << 2); // CLR_FREEZE
    let status = p.lw(T1, 0x0c);
    let current = p.lw(T1, 0x08);
    p.store(T1, 0x00, 0x2000);
    p.store(T1, 0x04, 0x2008);
    p.wait_for_dp();
    let after_status = p.lw(T1, 0x0c);
    let after_current = p.lw(T1, 0x08);

    let mut machine = p.machine();
    retire_all(&mut machine, &p);
    // The empty transfer started, so PIPE_BUSY and START_GCLK hold until SYNC_FULL.
    assert_eq!(reg(&machine, status), STATUS_RUNNING);
    assert_eq!(reg(&machine, current), 0x1000);
    assert_eq!(reg(&machine, after_status), STATUS_CBUF_READY);
    assert_eq!(reg(&machine, after_current), 0x2008);
}

#[test]
fn a_pending_transfer_follows_a_frozen_incremental_one() {
    // A frozen incremental extension keeps the transfer running; a new START and
    // END then wait as pending and run after it once FREEZE clears.
    let mut p = Program::new();
    p.commands(T0, 0x1000, &[SET_FILL_COLOR, FILL_RECTANGLE]);
    p.commands(T0, 0x3000, &[SYNC_FULL]);
    p.store(T1, 0x00, 0x1000);
    p.store(T1, 0x04, 0x1008);
    p.store(T1, 0x0c, 1 << 3); // SET_FREEZE
    p.store(T1, 0x04, 0x1010); // incremental, held by FREEZE
    p.store(T1, 0x00, 0x3000);
    p.store(T1, 0x04, 0x3008);
    let frozen_start = p.lw(T1, 0x00);
    let frozen_end = p.lw(T1, 0x04);
    p.store(T1, 0x0c, 1 << 2); // CLR_FREEZE
    p.wait_for_dp();
    let status = p.lw(T1, 0x0c);
    let current = p.lw(T1, 0x08);

    let mut machine = p.machine();
    retire_all(&mut machine, &p);
    assert_eq!(reg(&machine, frozen_start), 0x3000);
    assert_eq!(reg(&machine, frozen_end), 0x3008);
    assert_eq!(reg(&machine, status), STATUS_CBUF_READY);
    assert_eq!(reg(&machine, current), 0x3008);
    assert_eq!(
        machine.take_rdp_commands().unwrap().commands,
        [
            command(&[SET_FILL_COLOR]),
            command(&[FILL_RECTANGLE]),
            command(&[SYNC_FULL])
        ]
        .into_iter()
        .collect()
    );
}

#[test]
fn ends_before_current_or_start_stop_before_effects() {
    // The interface page only describes START <= CURRENT <= END.
    let mut below_current = Program::new();
    below_current.commands(T0, 0x1000, &[SET_FILL_COLOR, SET_FILL_COLOR]);
    below_current.store(T1, 0x00, 0x1000);
    below_current.store(T1, 0x04, 0x1010);
    below_current.store(T1, 0x04, 0x1008); // incremental END below CURRENT
    assert_unsupported_store(&below_current, 0xffff_ffff_a410_0004);

    let mut below_start = Program::new();
    below_start.store(T1, 0x00, 0x1008);
    below_start.store(T1, 0x04, 0x1000);
    assert_unsupported_store(&below_start, 0xffff_ffff_a410_0004);

    let mut pending_end_below_start = Program::new();
    pending_end_below_start.commands(T0, 0x1000, &[SET_FILL_COLOR]);
    pending_end_below_start.store(T1, 0x0c, 1 << 3); // SET_FREEZE
    pending_end_below_start.store(T1, 0x00, 0x1000);
    pending_end_below_start.store(T1, 0x04, 0x1008); // held by FREEZE
    pending_end_below_start.store(T1, 0x00, 0x1018);
    pending_end_below_start.store(T1, 0x04, 0x1010); // would wait behind it
    assert_unsupported_store(&pending_end_below_start, 0xffff_ffff_a410_0004);
}

#[test]
fn without_a_renderer_an_rdram_command_stops_its_transfer_before_effects() {
    // State commands need no renderer.
    let mut state = Program::new();
    state.commands(T0, 0x1000, &[SET_FILL_COLOR, SYNC_FULL]);
    state.store(T1, 0x00, 0x1000);
    state.store(T1, 0x04, 0x1010);
    state.wait_for_dp();
    let status = state.lw(T1, 0x0c);
    let mut machine = state.unrendered_machine();
    retire_all(&mut machine, &state);
    assert_eq!(reg(&machine, status), STATUS_CBUF_READY);
    assert!(!machine.rdp_output_pending());

    // FILL_RECTANGLE writes RDRAM: the END store has no effect at all.
    let mut fill = Program::new();
    fill.commands(T0, 0x1000, &[SET_FILL_COLOR, FILL_RECTANGLE]);
    fill.store(T1, 0x00, 0x1000);
    fill.store(T1, 0x04, 0x1010);
    assert_unsupported_store_on(fill.unrendered_machine(), &fill, 0xffff_ffff_a410_0004);

    // The second half of a texture rectangle completes it on an incremental END.
    let mut split = Program::new();
    split.commands(T0, 0x2000, &TEXTURE_RECTANGLE);
    split.store(T1, 0x00, 0x2000);
    split.store(T1, 0x04, 0x2008);
    split.store(T1, 0x04, 0x2010);
    assert_unsupported_store_on(split.unrendered_machine(), &split, 0xffff_ffff_a410_0004);
}

#[test]
fn hidden_rdram_is_guest_state_that_a_renderer_reads_and_completes() {
    let mut p = Program::new();
    p.commands(T0, 0x1000, &[SET_FILL_COLOR, FILL_RECTANGLE, SYNC_FULL]);
    p.store(T1, 0x00, 0x1000);
    p.store(T1, 0x04, 0x1018);
    let mut machine = p.machine();

    // Power-on: both ninth bits of every halfword set, as paraLLEl-RDP and ares start.
    let mut hidden = [0; 4];
    assert!(machine.read_hidden_rdram_for_rdp(0x2000, &mut hidden));
    assert_eq!(hidden, [HIDDEN_RDRAM_POWER_ON; 4]);
    assert_eq!(HIDDEN_RDRAM_POWER_ON, 0b11);
    assert!(
        !machine.read_hidden_rdram_for_rdp(0x2001, &mut hidden),
        "odd"
    );
    assert!(
        !machine.read_hidden_rdram_for_rdp(0x003f_fffc, &mut hidden),
        "past 4 MiB"
    );
    assert!(
        !Machine::new(VirtualAddress(0)).read_hidden_rdram_for_rdp(0, &mut hidden),
        "a profile without an RDP has no hidden RDRAM"
    );
    assert_eq!(
        machine.complete_rdp_with_hidden(
            &[],
            &[RdpHiddenWrite {
                address: 0x2000,
                values: &[0],
            }],
        ),
        Err(RdpCompletionError::NotPending)
    );

    assert_eq!(
        run_once(&mut machine, p.words.len()).exit,
        ExecutionExit::RdpOutputPending
    );
    let pending = machine.snapshot();
    let digest = machine.state_digest();
    let pixels = [0xab, 0xcd];

    // Invalid hidden writes reject the whole completion, data writes included.
    for (write, error) in [
        (
            RdpHiddenWrite {
                address: 0x2001,
                values: &[0],
            },
            RdpCompletionError::UnalignedHidden { address: 0x2001 },
        ),
        (
            RdpHiddenWrite {
                address: 0x2000,
                values: &[1, 4],
            },
            RdpCompletionError::InvalidHidden { address: 0x2002 },
        ),
        (
            RdpHiddenWrite {
                address: 0x003f_fffe,
                values: &[0, 0],
            },
            RdpCompletionError::Unmapped {
                address: 0x003f_fffe,
            },
        ),
    ] {
        assert_eq!(
            machine.complete_rdp_with_hidden(
                &[RdpWrite {
                    address: 0x2000,
                    bytes: &pixels,
                }],
                &[write],
            ),
            Err(error)
        );
        assert!(machine.rdp_output_pending());
        assert_eq!(machine.state_digest(), digest, "nothing applied");
    }

    assert_eq!(
        machine.complete_rdp_with_hidden(
            &[RdpWrite {
                address: 0x2000,
                bytes: &pixels,
            }],
            &[
                RdpHiddenWrite {
                    address: 0x2000,
                    values: &[0, 1, 2],
                },
                RdpHiddenWrite {
                    address: 0x2002,
                    values: &[3],
                },
            ],
        ),
        Ok(())
    );
    assert!(!machine.rdp_output_pending());
    assert!(machine.read_hidden_rdram_for_rdp(0x2000, &mut hidden));
    assert_eq!(hidden, [0, 3, 2, HIDDEN_RDRAM_POWER_ON], "applied in order");

    // Hidden RDRAM alone distinguishes two states, and restore brings it back.
    let mut other = Machine::new(VirtualAddress(0));
    other.restore(&pending);
    other
        .complete_rdp(&[RdpWrite {
            address: 0x2000,
            bytes: &pixels,
        }])
        .unwrap();
    assert!(other.read_hidden_rdram_for_rdp(0x2000, &mut hidden));
    assert_eq!(hidden, [HIDDEN_RDRAM_POWER_ON; 4], "complete_rdp keeps it");
    assert_ne!(other.state_digest(), machine.state_digest());
    other.restore(&machine.snapshot());
    assert_eq!(other.state_digest(), machine.state_digest());
    assert!(other.read_hidden_rdram_for_rdp(0x2000, &mut hidden));
    assert_eq!(hidden, [0, 3, 2, HIDDEN_RDRAM_POWER_ON]);
    other.restore(&pending);
    assert_eq!(other.state_digest(), digest);
    assert!(other.read_hidden_rdram_for_rdp(0x2000, &mut hidden));
    assert_eq!(hidden, [HIDDEN_RDRAM_POWER_ON; 4]);
}

/// Field layouts from "Reality Display Processor/Commands" rev. 5947: the
/// state commands keep their latest value, and Load Tile, Load Block and Load
/// TLUT set their tile's size with Set Tile Size's fields (angrylion-rdp-plus
/// `rdp_load_tile`, `rdp_load_block`, `rdp_load_tlut`).
#[test]
fn the_machine_records_rdp_state_and_the_tmem_a_renderer_returns() {
    let mut p = Program::new();
    p.commands(
        T0,
        0x1000,
        &[
            [0x3c11_2233, 0x4455_6677], // Set Combine, replaced below
            [0x2a00_0123, 0x0456_0789], // Set Key GB
            [0x2b00_0abc, 0x0000_0def], // Set Key R
            [0x2c01_2345, 0x0678_9abc], // Set Convert
            [0x2d00_1002, 0x0028_0030], // Set Scissor
            [0x2e00_0000, 0x1234_0056], // Set Prim Depth
            [0x2f00_00ff, 0x0000_0001], // Set Other Modes
            SET_FILL_COLOR,
            [0x3800_0000, 0x1111_1111], // Set Fog Color
            [0x3900_0000, 0x2222_2222], // Set Blend Color
            [0x3a00_0102, 0x3333_3333], // Set Prim Color
            [0x3b00_0000, 0x4444_4444], // Set Env Color
            [0x3d10_0000, 0x0000_3000], // Set Texture Image
            [0x3e00_0000, 0x0000_4000], // Set Mask (Z) Image
            [0x3f10_027f, 0x0000_5000], // Set Color Image
            [0x3510_0000, 0x0200_0000], // Set Tile 2
            [0x3500_0100, 0x0500_0000], // Set Tile 5
            [0x3200_4008, 0x0500_8010], // Set Tile Size 5, replaced by the load below
            [0x2700_0000, 0x0000_0000], // Sync Pipe: no state
            [0x3400_0000, 0x0207_c07c], // Load Tile 2
            [0x3300_0000, 0x0507_ff80], // Load Block 5
            [0x3000_0000, 0x0703_c000], // Load TLUT 7
            [0x3c00_0001, 0x0000_0002], // Set Combine
            SYNC_FULL,
        ],
    );
    p.store(T1, 0x00, 0x1000);
    p.store(T1, 0x04, 0x10c0);
    let mut machine = p.machine();
    assert!(Machine::new(VirtualAddress(0)).rdp_state().is_none());
    let power_on = machine.rdp_state().unwrap();
    assert!(power_on.commands.is_empty());
    assert_eq!(
        power_on.tmem, &[0; RDP_TMEM_BYTES],
        "paraLLEl-RDP clears TMEM"
    );

    assert_eq!(
        run_once(&mut machine, p.words.len()).exit,
        ExecutionExit::RdpOutputPending
    );
    // While pending, the record holds this submission's state but not its TMEM.
    assert!(machine.rdp_state().is_none());
    let expected = [
        [0x2a00_0123, 0x0456_0789],
        [0x2b00_0abc, 0x0000_0def],
        [0x2c01_2345, 0x0678_9abc],
        [0x2d00_1002, 0x0028_0030],
        [0x2e00_0000, 0x1234_0056],
        [0x2f00_00ff, 0x0000_0001],
        [0x3700_0000, 0x1234_5678],
        [0x3800_0000, 0x1111_1111],
        [0x3900_0000, 0x2222_2222],
        [0x3a00_0102, 0x3333_3333],
        [0x3b00_0000, 0x4444_4444],
        [0x3c00_0001, 0x0000_0002],
        [0x3d10_0000, 0x0000_3000],
        [0x3e00_0000, 0x0000_4000],
        [0x3f10_027f, 0x0000_5000],
        [0x3510_0000, 0x0200_0000],
        [0x3500_0100, 0x0500_0000],
        [0x3200_0000, 0x0207_c07c],
        [0x3200_0000, 0x0507_ff80],
        [0x3200_0000, 0x0703_c000],
    ];
    let pending = machine.snapshot();
    let digest = machine.state_digest();

    let mut tmem = [0; RDP_TMEM_BYTES];
    for (index, byte) in tmem.iter_mut().enumerate() {
        *byte = (index * 7 + 1) as u8;
    }
    assert_eq!(
        machine.finish_rdp_submission(RdpCompletion {
            writes: &[RdpWrite {
                address: 0x003f_fffe,
                bytes: &[0, 0, 0, 0],
            }],
            hidden: &[],
            tmem: Some(&tmem),
        }),
        Err(RdpCompletionError::Unmapped {
            address: 0x003f_fffe
        })
    );
    assert_eq!(machine.state_digest(), digest, "nothing applied");
    assert!(machine.rdp_output_pending());
    assert_eq!(
        machine.finish_rdp_submission(RdpCompletion {
            tmem: Some(&tmem),
            ..RdpCompletion::default()
        }),
        Ok(())
    );
    assert!(!machine.rdp_output_pending());
    let state = machine.rdp_state().unwrap();
    assert_eq!(state.commands, expected);
    assert_eq!(state.tmem, &tmem);

    // The record alone distinguishes two states, and restore brings it back.
    let mut other = Machine::new(VirtualAddress(0));
    other.restore(&pending);
    assert!(other.rdp_state().is_none());
    other.complete_rdp(&[]).unwrap();
    assert_eq!(other.rdp_state().unwrap().commands, expected);
    assert_eq!(
        other.rdp_state().unwrap().tmem,
        &[0; RDP_TMEM_BYTES],
        "complete_rdp keeps TMEM"
    );
    assert_ne!(other.state_digest(), machine.state_digest());
    other.restore(&machine.snapshot());
    assert_eq!(other.state_digest(), machine.state_digest());
    assert_eq!(other.rdp_state().unwrap().tmem, &tmem);
}

#[test]
fn the_expansion_pak_adds_hidden_rdram_at_its_power_on_value() {
    let mut machine = Program::new().machine();
    let base = machine.state_digest();
    machine.install_expansion_pak().unwrap();
    assert_ne!(
        machine.state_digest(),
        base,
        "the RAM and hidden RDRAM grow"
    );
    let mut hidden = vec![0; 0x20_0000];
    assert!(machine.read_hidden_rdram_for_rdp(0, &mut hidden));
    assert!(hidden.iter().all(|&value| value == HIDDEN_RDRAM_POWER_ON));
}

#[test]
fn a_host_rendered_submission_holds_the_guest_until_its_writes_apply() {
    let mut p = Program::new();
    p.commands(T0, 0x1000, &[SET_FILL_COLOR, FILL_RECTANGLE, SYNC_FULL]);
    p.store(T0, 0x2000, 0x1111_1111); // the renderer will overwrite this word
    p.store(T1, 0x00, 0x1000);
    p.store(T1, 0x04, 0x1018);
    let submitted = p.words.len();
    let pixel = p.lw(T0, 0x2000);
    // The three commands occupy the DPC for 12 ticks after the store, and
    // the SyncFull drains for 116 more.
    p.words.extend([0; 128]);
    let intr = p.lw(T2, 0x08);

    let mut machine = p.machine();
    assert_eq!(
        machine.complete_rdp(&[]),
        Err(RdpCompletionError::NotPending)
    );
    assert_eq!(
        run_once(&mut machine, p.words.len()),
        RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: submitted as u64,
        }
    );
    let mut mixed = p.machine();
    assert_eq!(
        run_once(&mut mixed, submitted - 1).exit,
        ExecutionExit::BudgetExhausted
    );
    let submission = mixed.run_integer_ir(RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(
        submission.run,
        RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: 1
        }
    );
    assert_eq!(submission.ir_retired, 1);
    assert_eq!(mixed.state_digest(), machine.state_digest());
    assert!(machine.rdp_output_pending());
    assert_eq!(
        machine.record_test_write(PhysicalAddress(0x3000), 1),
        Err(TestWriteError::UnfinishedTick),
        "host input waits for the store's tick to finish"
    );
    assert!(
        !machine.set_rdp_output(RdpOutput::Unavailable),
        "selected at reset only"
    );
    // The guest cannot continue, and the DP interrupt is not yet observable.
    assert_eq!(
        run_once(&mut machine, p.words.len()),
        RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: 0,
        }
    );
    assert_eq!(machine.take_rdp_commands().unwrap().commands.len(), 3);
    assert_eq!(mixed.take_rdp_commands().unwrap().commands.len(), 3);

    // The renderer reads what it needs without guest effects.
    let digest = machine.state_digest();
    let mut list = [0; 8];
    assert!(machine.read_rdram_for_rdp(0x1008, &mut list));
    assert_eq!(list, [0x36, 0x05, 0x00, 0x28, 0, 0, 0, 0]);
    assert!(
        !machine.read_rdram_for_rdp(0x003f_fffc, &mut list),
        "past 4 MiB"
    );
    assert_eq!(machine.state_digest(), digest);

    // A write outside RDRAM rejects the whole completion.
    let pixels = [0xab, 0xcd, 0xef, 0x01];
    assert_eq!(
        machine.complete_rdp(&[
            RdpWrite {
                address: 0x2000,
                bytes: &pixels,
            },
            RdpWrite {
                address: 0x0040_0000,
                bytes: &pixels,
            },
        ]),
        Err(RdpCompletionError::Unmapped {
            address: 0x0040_0000
        })
    );
    assert_eq!(machine.state_digest(), digest, "nothing applied");

    // A snapshot taken while waiting restores the wait.
    let saved = machine.snapshot();
    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&saved);
    assert!(restored.rdp_output_pending());
    assert_eq!(restored.state_digest(), digest);

    assert_eq!(
        machine.complete_rdp(&[RdpWrite {
            address: 0x2000,
            bytes: &pixels,
        }]),
        Ok(())
    );
    assert!(!machine.rdp_output_pending());
    assert_ne!(machine.state_digest(), digest);
    let remaining = p.words.len() - submitted;
    assert_eq!(
        run_once(&mut machine, remaining),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: remaining as u64,
        }
    );
    assert_eq!(
        mixed.complete_rdp(&[RdpWrite {
            address: 0x2000,
            bytes: &pixels
        }]),
        Ok(())
    );
    assert_eq!(
        mixed
            .run_integer_ir(RunRequest {
                instruction_budget: remaining as u64,
                stop_at: None,
                event_at: None,
            })
            .run,
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: remaining as u64
        }
    );
    assert_eq!(mixed.state_digest(), machine.state_digest());
    assert_eq!(reg(&machine, pixel), 0xabcd_ef01);
    assert_eq!(reg(&machine, intr), 1 << 5);
}

#[test]
fn the_dp_interrupt_of_a_pending_submission_waits_for_its_completion() {
    // MIPS IV rev. 3.2: Status IE (bit 0) with IM2 (bit 10) takes the RCP
    // interrupt on Cause.IP2 once MI_MASK enables DP.
    let mut p = Program::new();
    p.commands(T0, 0x1000, &[SET_FILL_COLOR, FILL_RECTANGLE, SYNC_FULL]);
    p.store(T2, 0x0c, 2 << 10); // MI_MASK set DP
    p.li(T3, 0x401);
    p.words.push(0x4080_6000 | T3 << 16); // mtc0 t3, Status
    p.store(T1, 0x00, 0x1000);
    p.store(T1, 0x04, 0x1018);
    let submitted = p.words.len() as u64;
    // Wait here: the three commands occupy the DPC for 12 ticks and the
    // SyncFull drains for 116 more.
    p.words.extend([0x1000_ffff, 0]); // beq zero, zero, self

    let mut machine = p.machine();
    let mut unrendered = p.unrendered_machine();
    assert_ne!(
        machine.state_digest(),
        unrendered.state_digest(),
        "the output mode is fingerprinted at reset"
    );
    assert!(unrendered.set_rdp_output(RdpOutput::Host));
    assert_eq!(machine.state_digest(), unrendered.state_digest());
    for retired in [submitted, 0] {
        assert_eq!(
            run_once(&mut machine, p.words.len()),
            RunReport {
                exit: ExecutionExit::RdpOutputPending,
                retired,
            }
        );
    }
    let held = ControllerState {
        buttons: 0x8000,
        x: 0,
        y: 0,
    };
    assert!(!machine.set_controller(held), "SI progress is still to run");
    assert!(!machine.set_extra_controller(1, Some(held)));
    assert!(!machine.set_extra_pak(1, Some(Accessory::RumblePak)));
    let pending = machine.state_digest();
    machine.complete_rdp(&[]).unwrap();
    let applied = machine.state_digest();
    assert_ne!(applied, pending, "the applied stage is fingerprinted");
    assert!(!machine.set_controller(held));
    assert!(!machine.set_extra_controller(1, Some(held)));
    assert!(!machine.set_extra_pak(1, Some(Accessory::RumblePak)));
    let delivered = run_once(&mut machine, 1000);
    assert_eq!(delivered.exit, ExecutionExit::InterruptDelivered);
    assert!(delivered.retired > 0, "{delivered:?}");
}

#[test]
fn the_renderer_sees_rdram_as_the_store_left_it_before_same_tick_dma() {
    // The model's SP DMA from DMEM to RDRAM writes its first 8-byte beat 25
    // ticks after it starts and then one every second tick (sp_dma.rs). With
    // the END store 24 ticks after the start a beat falls in the store's tick;
    // one nop later it does not. In both
    // phases the renderer must read RDRAM as it was before the store's tick, and
    // the deferred rest of the tick must run exactly once, leaving RDRAM as an
    // unrendered submission of the same length would, at the store's tick and
    // while the DMA continues under later instructions.
    const SP_REGS: u32 = 13;
    const TRAILING_NOPS: usize = 6;
    const END_VALUE: u32 = 14;
    const TARGET: u32 = 0x2000;
    let program = |fill: [u32; 2], pad: usize| {
        let mut p = Program::new();
        p.lui(SP_REGS, 0xa404);
        let dmem: Vec<[u32; 2]> = (0..8).map(|i| [0xdead_0000 | i, 0xbeef_0000 | i]).collect();
        p.commands(SP_DMEM, 0, &dmem);
        p.commands(T0, 0x1000, &[SET_FILL_COLOR, fill]);
        p.store(T1, 0x00, 0x1000);
        p.store(SP_REGS, 0x00, 0); // SP_MEM_ADDR
        p.store(SP_REGS, 0x04, TARGET); // SP_DRAM_ADDR
        p.li(END_VALUE, 0x1010);
        p.store(SP_REGS, 0x0c, 63); // SP_WR_LEN: 64 bytes, starting the DMA
        p.words.extend(std::iter::repeat_n(0, pad)); // nops select the beat phase
        p.sw(END_VALUE, 0x04, T1); // DPC_END
        p.words.extend([0; TRAILING_NOPS]);
        p
    };
    let rdram = |machine: &Machine| {
        let mut bytes = [0; 64];
        assert!(machine.read_rdram_for_rdp(TARGET, &mut bytes));
        bytes
    };
    for (pad, beat_at_the_store) in [(23, true), (24, false)] {
        let rendered = program(FILL_RECTANGLE, pad);
        let mut machine = rendered.machine();
        let before_store = rendered.words.len() - 1 - TRAILING_NOPS;
        assert_eq!(
            run_once(&mut machine, before_store).retired,
            before_store as u64
        );
        let before = rdram(&machine);
        assert_eq!(
            run_once(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::RdpOutputPending,
                retired: 1,
            }
        );
        assert_eq!(rdram(&machine), before, "pad {pad}");
        assert_eq!(machine.run_rsp(0), None, "no RSP entry inside the tick");
        machine.complete_rdp(&[]).unwrap();
        assert_eq!(machine.run_rsp(0), None, "the tick is still unfinished");
        assert_eq!(
            run_once(&mut machine, 0),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 0,
            }
        );
        assert!(machine.run_rsp(0).is_some(), "the tick has finished");

        // SET_FILL_COLOR accesses no RDRAM, so this submission runs straight on.
        let unrendered = program(SET_FILL_COLOR, pad);
        let mut reference = unrendered.unrendered_machine();
        retire_all_but_last(&mut reference, before_store + 1);
        assert_eq!(rdram(&machine), rdram(&reference), "pad {pad}");
        assert_eq!(rdram(&reference) != before, beat_at_the_store, "pad {pad}");
        for machine in [&mut machine, &mut reference] {
            retire_all_but_last(machine, TRAILING_NOPS);
        }
        assert_eq!(rdram(&machine), rdram(&reference), "pad {pad} later");
    }
}

/// One command of `opcode` with zero operands, `doublewords` long.
fn padded(opcode: u32, doublewords: usize) -> Vec<[u32; 2]> {
    let mut command = vec![[0, 0]; doublewords];
    command[0][0] = opcode << 24;
    command
}

#[test]
fn every_command_class_that_accesses_rdram_needs_a_renderer() {
    // Commands rev. 5947: the eight triangle forms (4 doublewords for the edges,
    // 8 for shade, 8 for texture and 2 for depth coefficients), the texture
    // rectangles, the TLUT, block and tile loads, and the fill rectangle read or
    // write RDRAM. Syncs, tile and image setup only change RDP state.
    let triangle = |opcode: u32| {
        let shade = if opcode & 4 != 0 { 8 } else { 0 };
        let texture = if opcode & 2 != 0 { 8 } else { 0 };
        let depth = if opcode & 1 != 0 { 2 } else { 0 };
        (opcode, 4 + shade + texture + depth, true)
    };
    let mut cases: Vec<(u32, usize, bool)> = (0x08..=0x0f).map(triangle).collect();
    cases.extend([
        (0x24, 2, true),  // Texture Rectangle
        (0x25, 2, true),  // Texture Rectangle Flip
        (0x30, 1, true),  // Load TLUT
        (0x33, 1, true),  // Load Block
        (0x34, 1, true),  // Load Tile
        (0x36, 1, true),  // Fill Rectangle
        (0x27, 1, false), // Sync Pipe
        (0x32, 1, false), // Set Tile Size
        (0x35, 1, false), // Set Tile
        (0x3d, 1, false), // Set Texture Image
        (0x3f, 1, false), // Set Color Image
    ]);
    for (opcode, doublewords, accesses_rdram) in cases {
        // One doubleword short, the command is not complete and nothing stops.
        let mut short = Program::new();
        short.commands(T0, 0x1000, &padded(opcode, doublewords));
        short.store(T1, 0x00, 0x1000);
        short.store(T1, 0x04, 0x1000 + 8 * (doublewords as u32 - 1));
        let mut machine = short.unrendered_machine();
        retire_all(&mut machine, &short);
        assert_eq!(
            machine.take_rdp_commands(),
            Some(RdpCapture::default()),
            "opcode {opcode:#x}"
        );

        let mut p = Program::new();
        p.commands(T0, 0x1000, &padded(opcode, doublewords));
        p.store(T1, 0x00, 0x1000);
        p.store(T1, 0x04, 0x1000 + 8 * doublewords as u32);
        if accesses_rdram {
            assert_unsupported_store_on(p.unrendered_machine(), &p, 0xffff_ffff_a410_0004);
        } else {
            let mut machine = p.unrendered_machine();
            retire_all(&mut machine, &p);
            assert_eq!(
                machine.take_rdp_commands().unwrap().commands.len(),
                1,
                "opcode {opcode:#x}"
            );
        }
    }
}

/// Compare the raw MI.DP edge for matched pairs of upload lists. Keep the
/// image, tile, LoadSyncs, list length and polling loop identical. This
/// exercises the DPC interface only, without depending on rendered pixels.
fn upload_count(load: [u32; 2], width: u32, repeats: usize) -> u64 {
    let mut p = Program::new();
    let line = if load[0] == 0x3400_0000 { width / 4 } else { 0 };
    let mut list = vec![
        [0x3d10_0000 | (width - 1), 0x0002_8800], // aligned RGBA16
        [0x3510_0000 | (line << 9), 0x0700_0000], // tile 7
    ];
    for _ in 0..repeats {
        list.extend([[0x2600_0000, 0], load]);
    }
    list.push(SYNC_FULL);
    p.commands(T0, 0x1000, &list);
    p.store(T1, 0, 0x1000);
    p.store(T1, 4, 0x1000 + list.len() as u32 * 8);
    let setup = p.words.len();
    p.words.extend([
        0x8d4b_0008, // lw t3, MI_INTR(t2)
        0x316b_0020, // andi t3, t3, DP
        0x1160_fffd, // beqz t3, poll
        0,
    ]);
    let mut machine = p.machine();
    assert_eq!(
        run(&mut machine, setup).exit,
        ExecutionExit::BudgetExhausted
    );
    let start = machine.observe_cpu().time.ticks();
    let request = RunRequest {
        stop_at: Some(VirtualAddress(ENTRY.0 + p.words.len() as u64 * 4)),
        instruction_budget: 100_000,
        event_at: None,
    };
    assert_eq!(machine.run(request).exit, ExecutionExit::ReachedPc);
    (machine.observe_cpu().time.ticks() - start) / 2
}

#[test]
fn texture_upload_cost_is_visible_at_raw_dp() {
    // Accu64 8dd51ed7 docs/qualification/rdp-texture.md, signed Count
    // brackets for the load-minus-control arms, not total list times.
    let control = upload_count([0, 0], 1, 16);
    for (bytes, dxt, counts) in [
        (128, 1024, 659..=1274),    // Short width-one RGBA16 LoadBlock
        (512, 512, 2651..=2884),    // #1128, 512-byte holdout
        (2048, 256, 10355..=10549), // #1408, aligned control
        (4096, 128, 20556..=20966), // #1408, aligned
        (4096, 256, 20599..=20985),
    ] {
        let load = [0x3300_0000, 0x0700_0000 | ((bytes / 2 - 1) << 12) | dxt];
        let added = upload_count(load, 1, 16).checked_sub(control).unwrap();
        assert!(counts.contains(&added), "{bytes} bytes added {added} Count");
    }
}

#[test]
fn tiled_uploads_pay_for_extra_rows_at_equal_payload() {
    // N64Research ac4def44, 1_parallel_fix/4_rdp_timing_v3/hardware/
    // rdp_timing_005.txt, VI-off Count min/max across 5 NTSC runs.
    // Subtract the latest block from earliest tile and vice versa.
    for (w, h, dxt, extra) in [
        (8, 8, 1024, 1503 - 675..=1539 - 639),
        (16, 16, 512, 2960 - 1602..=2997 - 1575),
        (32, 32, 256, 6543 - 5463..=6570 - 5418),
        (64, 32, 128, 11628 - 10566..=11655 - 10485),
    ] {
        let tile = [0x3400_0000, 0x0700_0000 | ((w - 1) << 14) | ((h - 1) << 2)];
        let block = [0x3300_0000, 0x0700_0000 | ((w * h - 1) << 12) | dxt];
        let added = upload_count(tile, w, 8)
            .checked_sub(upload_count(block, w, 8))
            .unwrap();
        assert!(extra.contains(&added), "{w}x{h} tiled added {added} Count");
    }
}

#[test]
fn full_sync_waits_only_for_preceding_work_across_stores_and_restore() {
    let mut p = Program::new();
    let load = [0x3300_0000, 0x0703_f400]; // 128 bytes
    p.commands(
        T0,
        0x1000,
        &[
            [0x3d10_0000, 0x2800],
            [0x3510_0000, 0x0700_0000],
            load,
            SYNC_FULL,
            SYNC_FULL,
            load,
            SYNC_FULL,
        ],
    );
    p.store(T1, 0, 0x1000);
    p.store(T1, 4, 0x1018);
    let start = p.words.len() - 1;
    // Subsequent END finishes the first task and submits a second.
    // Acknowledge before any edge.
    p.store(T1, 4, 0x1038);
    let cursor = p.lw(T1, 8);
    p.store(T2, 0, 0x800);
    let split = p.words.len();

    // In this no-stall profile, the END sample starts service. Each command
    // takes 4 ticks, the two 128-byte blocks the nominal 112 ticks each more
    // and each SyncFull a 116-tick drain, including time elapsed between
    // stores. The first SyncFull is due at +244 and the duplicate at +364;
    // check both sides of each, acknowledging in between. The last is due
    // at +600.
    p.words.resize(start + 243, 0);
    let before = p.lw(T2, 8);
    let first = p.lw(T2, 8);
    let running = p.lw(T1, 12);
    p.words.resize(start + 250, 0);
    p.store(T2, 0, 0x800);
    p.store(T1, 12, 1 << 7); // Clear PIPE counter while still running.
    let cleared_at = p.words.len() - 1;
    p.words.resize(start + 363, 0);
    let before_duplicate = p.lw(T2, 8);
    let duplicate = p.lw(T2, 8);
    p.store(T2, 0, 0x800);
    p.words.resize(start + 599, 0);
    let between = p.lw(T2, 8);
    let second = p.lw(T2, 8);
    let done = p.lw(T1, 12);
    let elapsed = p.lw(T1, 0x18);
    p.store(T2, 0, 0x800);
    let acknowledged = p.lw(T2, 8);
    let stopped = p.lw(T1, 0x18);

    let mut machine = p.machine();
    assert_eq!(
        run(&mut machine, split).exit,
        ExecutionExit::BudgetExhausted
    );
    machine.take_rdp_commands();
    let mut restored = p.machine();
    let state = pinch64_core::Snapshot::from_bytes(&machine.snapshot_bytes(), &restored).unwrap();
    restored.restore(&state);
    assert_eq!(machine.state_digest(), restored.state_digest());
    let remaining = p.words.len() - split;
    assert_eq!(
        run(&mut machine, remaining).exit,
        ExecutionExit::BudgetExhausted
    );
    assert_eq!(
        restored
            .run_integer_ir(RunRequest {
                instruction_budget: remaining as u64,
                stop_at: None,
                event_at: None,
            })
            .run
            .exit,
        ExecutionExit::BudgetExhausted
    );
    assert_eq!(machine.state_digest(), restored.state_digest());
    for (register, expected) in [
        // Read a few ticks after END: the first fetch has not reached CURRENT.
        (cursor, 0x1000),
        (before, 0),
        (first, 0x20),
        // The later commands are still pending.
        (running, STATUS_RUNNING | STATUS_CMD_BUSY),
        (before_duplicate, 0),
        (duplicate, 0x20),
        (between, 0),
        (second, 0x20),
        (done, STATUS_CBUF_READY),
        (acknowledged, 0),
    ] {
        assert_eq!(reg(&machine, register), expected, "r{register}");
    }
    let clocks = ((start + 600) * 2 / 3) - (cleared_at * 2 / 3);
    assert_eq!(reg(&machine, elapsed), clocks as u32);
    assert_eq!(reg(&machine, stopped), clocks as u32);
}
