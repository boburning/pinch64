// SPDX-License-Identifier: GPL-3.0-or-later

//! RDP command interface (DPC) registers, command DMA and the MI DP interrupt.
//!
//! Expectations come from N64brew "Reality Display Processor/Interface" rev. 5765
//! (<https://n64brew.dev/wiki/Reality_Display_Processor/Interface?oldid=5765>):
//! START latches a pending start, END starts it or extends the last transfer,
//! CURRENT equals END after a transfer, FREEZE suspends the DMA but still
//! updates the pending bits, and PIPE_BUSY spans from the DMA start to SYNC_FULL.
//! Command lengths come from "Reality Display Processor/Commands" rev. 5947, and
//! the DP interrupt is MI source 5 with ClearDP at MI_MODE bit 11
//! (<https://n64brew.dev/wiki/MIPS_Interface?oldid=5753>).
//!
//! Commands that access RDRAM need a host renderer; most tests attach one that
//! writes nothing, so only the interface behavior is under test.

use pinch64_core::{
    Access, CartridgeImage, ControllerState, ExecutionExit, Machine, PhysicalAddress, RdpCapture,
    RdpCompletionError, RdpOutput, RdpWrite, RunReport, RunRequest, TestWriteError, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);

// Register numbers used by the programs.
const T0: u32 = 8; // RDRAM (KSEG1)
const T1: u32 = 9; // DPC registers
const T2: u32 = 10; // MI registers
const T3: u32 = 11; // scratch value
const SP_DMEM: u32 = 12;

const STATUS_FREEZE: u32 = 1 << 1;
const STATUS_PIPE_BUSY: u32 = 1 << 5;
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

fn retire_all(machine: &mut Machine, program: &Program) {
    let budget = program.words.len();
    assert_eq!(
        run(machine, budget),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: budget as u64
        }
    );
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
    let start = p.lw(T1, 0x00);
    let end = p.lw(T1, 0x04);
    let current = p.lw(T1, 0x08);
    let status = p.lw(T1, 0x2c); // DPC_STATUS through the first 0x20 mirror
    let mi_intr = p.lw(T2, 0x08);
    p.store(T2, 0x00, 0x800); // MI_MODE ClearDP
    let cleared = p.lw(T2, 0x08);

    let mut machine = p.machine();
    retire_all(&mut machine, &p);
    assert_eq!(reg(&machine, pending_status), STATUS_START_PENDING);
    assert_eq!(reg(&machine, pending_current), 0);
    assert_eq!(reg(&machine, start), 0x1000);
    assert_eq!(reg(&machine, end), 0x1028);
    assert_eq!(reg(&machine, current), 0x1028);
    // SYNC_FULL ended PIPE_BUSY; nothing is pending.
    assert_eq!(reg(&machine, status), 0);
    assert_eq!(reg(&machine, mi_intr), 1 << 5);
    assert_eq!(reg(&machine, cleared), 0);

    let digest = machine.state_digest();
    assert_eq!(
        machine.take_rdp_commands(),
        Some(RdpCapture {
            commands: vec![
                command(&[SET_FILL_COLOR]),
                command(&[FILL_RECTANGLE]),
                command(&TEXTURE_RECTANGLE),
                command(&[SYNC_FULL]),
            ],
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
        assert_eq!(reg(&machine, current), 0x2008);
        assert_eq!(reg(&machine, status), STATUS_PIPE_BUSY);
        assert_eq!(reg(&machine, resumed), 0x2010);
        assert_eq!(reg(&machine, resumed_status), STATUS_PIPE_BUSY);
        assert_eq!(
            machine.take_rdp_commands().unwrap().commands,
            vec![command(&TEXTURE_RECTANGLE)]
        );
        let digest = machine.state_digest();
        assert_eq!(*terminal.get_or_insert(digest), digest);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&saved);
    }
}

#[test]
fn freeze_holds_the_transfer_while_start_and_end_stay_pending() {
    let mut p = Program::new();
    p.commands(T0, 0x3000, &[SET_FILL_COLOR, SYNC_FULL]);
    p.store(T1, 0x0c, 0x3c0 | 1 << 3); // clear all counters, SET_FREEZE
    p.store(T1, 0x00, 0x3000);
    p.store(T1, 0x04, 0x3010);
    let frozen_status = p.lw(T1, 0x0c);
    let frozen_current = p.lw(T1, 0x08);
    let frozen_intr = p.lw(T2, 0x08);
    p.store(T1, 0x0c, 1 << 2); // CLR_FREEZE
    let status = p.lw(T1, 0x0c);
    let current = p.lw(T1, 0x08);
    let intr = p.lw(T2, 0x08);

    let mut machine = p.machine();
    retire_all(&mut machine, &p);
    assert_eq!(
        reg(&machine, frozen_status),
        STATUS_FREEZE | STATUS_END_PENDING | STATUS_START_PENDING
    );
    assert_eq!(reg(&machine, frozen_current), 0);
    assert_eq!(reg(&machine, frozen_intr), 0);
    assert_eq!(reg(&machine, status), 0);
    assert_eq!(reg(&machine, current), 0x3010);
    assert_eq!(reg(&machine, intr), 1 << 5);
    assert_eq!(
        machine.take_rdp_commands().unwrap().commands,
        vec![command(&[SET_FILL_COLOR]), command(&[SYNC_FULL])]
    );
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
    let status = p.lw(T1, 0x0c);

    let mut machine = p.machine();
    retire_all(&mut machine, &p);
    assert_eq!(reg(&machine, status), 1);
    assert_eq!(
        machine.take_rdp_commands().unwrap().commands,
        vec![command(&[FILL_RECTANGLE]), command(&[SYNC_FULL])]
    );
}

#[test]
fn sync_full_reaches_cause_ip2_only_through_the_mi_mask() {
    let mut p = Program::new();
    p.commands(T0, 0x0400, &[SYNC_FULL]);
    p.store(T1, 0x00, 0x0400);
    p.store(T1, 0x04, 0x0408);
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
    // SET_FLUSH has no qualified behavior in this model.
    let mut flush = Program::new();
    flush.store(T1, 0x0c, 1 << 5);
    assert_unsupported_store(&flush, 0xffff_ffff_a410_000c);

    // Setting and clearing FREEZE together is undocumented.
    let mut both = Program::new();
    both.store(T1, 0x0c, 0b1100);
    assert_unsupported_store(&both, 0xffff_ffff_a410_000c);

    // A transfer reaching past the 4 MiB cartridge-profile RDRAM.
    let mut outside = Program::new();
    outside.store(T1, 0x00, 0x003f_fff8);
    outside.store(T1, 0x04, 0x0040_0008);
    assert_unsupported_store(&outside, 0xffff_ffff_a410_0004);

    // DPC_CLOCK needs cycle timing.
    let mut clock = Program::new();
    clock.lw(T1, 0x10);
    let mut machine = clock.machine();
    retire_all_but_last(&mut machine, clock.words.len() - 1);
    assert_eq!(
        run(&mut machine, 1).exit,
        ExecutionExit::UnsupportedAddress {
            address: VirtualAddress(0xffff_ffff_a410_0010),
            access: Access::Load,
        }
    );
}

#[test]
fn an_empty_pending_transfer_is_promoted_when_freeze_clears() {
    // Interface rev. 5765: START = END is a valid zero-byte transfer, and FREEZE
    // only defers it. Once it runs, nothing is pending and CURRENT equals END.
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
    let after_status = p.lw(T1, 0x0c);
    let after_current = p.lw(T1, 0x08);

    let mut machine = p.machine();
    retire_all(&mut machine, &p);
    // The empty transfer started, so PIPE_BUSY is set until SYNC_FULL.
    assert_eq!(reg(&machine, status), STATUS_PIPE_BUSY);
    assert_eq!(reg(&machine, current), 0x1000);
    assert_eq!(reg(&machine, after_status), 0);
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
    let frozen_status = p.lw(T1, 0x0c);
    let frozen_current = p.lw(T1, 0x08);
    p.store(T1, 0x0c, 1 << 2); // CLR_FREEZE
    let status = p.lw(T1, 0x0c);
    let current = p.lw(T1, 0x08);

    let mut machine = p.machine();
    retire_all(&mut machine, &p);
    assert_eq!(
        reg(&machine, frozen_status),
        STATUS_FREEZE | STATUS_PIPE_BUSY | STATUS_END_PENDING | STATUS_START_PENDING
    );
    assert_eq!(reg(&machine, frozen_current), 0x1008);
    assert_eq!(reg(&machine, status), 0);
    assert_eq!(reg(&machine, current), 0x3008);
    assert_eq!(
        machine.take_rdp_commands().unwrap().commands,
        vec![
            command(&[SET_FILL_COLOR]),
            command(&[FILL_RECTANGLE]),
            command(&[SYNC_FULL])
        ]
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

    let mut start_after_pending_end = Program::new();
    start_after_pending_end.store(T1, 0x0c, 1 << 3); // SET_FREEZE
    start_after_pending_end.store(T1, 0x00, 0x1000);
    start_after_pending_end.store(T1, 0x04, 0x1008);
    start_after_pending_end.store(T1, 0x00, 0x1010); // START beyond the pending END
    assert_unsupported_store(&start_after_pending_end, 0xffff_ffff_a410_0000);
}

#[test]
fn without_a_renderer_an_rdram_command_stops_its_transfer_before_effects() {
    // State commands need no renderer.
    let mut state = Program::new();
    state.commands(T0, 0x1000, &[SET_FILL_COLOR, SYNC_FULL]);
    state.store(T1, 0x00, 0x1000);
    state.store(T1, 0x04, 0x1010);
    let status = state.lw(T1, 0x0c);
    let mut machine = state.unrendered_machine();
    retire_all(&mut machine, &state);
    assert_eq!(reg(&machine, status), 0);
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
fn a_host_rendered_submission_holds_the_guest_until_its_writes_apply() {
    let mut p = Program::new();
    p.commands(T0, 0x1000, &[SET_FILL_COLOR, FILL_RECTANGLE, SYNC_FULL]);
    p.store(T0, 0x2000, 0x1111_1111); // the renderer will overwrite this word
    p.store(T1, 0x00, 0x1000);
    p.store(T1, 0x04, 0x1018);
    let submitted = p.words.len();
    let pixel = p.lw(T0, 0x2000);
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
    p.words.push(0); // nop, never reached before the interrupt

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
    let pending = machine.state_digest();
    machine.complete_rdp(&[]).unwrap();
    let applied = machine.state_digest();
    assert_ne!(applied, pending, "the applied stage is fingerprinted");
    assert!(!machine.set_controller(held));
    assert_eq!(
        run_once(&mut machine, p.words.len()),
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 0,
        }
    );
}

#[test]
fn the_renderer_sees_rdram_as_the_store_left_it_before_same_tick_dma() {
    // The model's SP DMA from DMEM to RDRAM writes an 8-byte beat every second
    // tick after it starts (sp_dma.rs). With the END store one tick after the
    // start a beat falls in the store's tick; one nop later it does not. In both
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
    for (pad, beat_at_the_store) in [(0, true), (1, false)] {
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
