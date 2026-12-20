// SPDX-License-Identifier: GPL-3.0-or-later

//! The 64DD drive with no disk inserted and no cartridge, as its IPL sees it.
//!
//! Register addresses, the status and BM_CTL bits and the mechanism
//! interrupt acknowledge come from libultra's 64DD driver as decompiled in
//! ultralib (e24c836796df4bf520ff8b11a5c9d2cea3a66cbd): `piint.h` (`LEO_*`)
//! and `__osLeoInterrupt`, which receives the drive on Cause bit 11
//! (`CAUSE_IP4` in `R4300.h`, enabled by `OS_IM_CART`). Command results with no disk, the drive ID, the
//! clock commands and HARD_RESET's key follow ares's `n64/dd` comparator.
//! Open-bus values follow N64brew PI rev. 5761, as in `cartridge_bus.rs`.

use pinch64_core::{
    DiskDriveIpl, DiskDriveIplError, ExecutionExit, Ipl3BootError, Machine, PhysicalAddress,
    RunRequest, VirtualAddress,
};
use std::sync::Arc;

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a000_1000);

// Registers used by the guest programs.
const ASIC: u32 = 8; // t0 = 0xA5000500, the ASIC registers
const IPL: u32 = 9; // t1 = 0xA6000000, the IPL ROM
const VALUE: u32 = 10; // t2, scratch
const MASK: u32 = 11; // t3, scratch
const PI: u32 = 12; // t4 = 0xA4600000
const BUFFER: u32 = 13; // t5 = 0xA5000000, the C2 buffer

// ASIC register offsets from LEO_BASE_REG + 0x500.
const DATA: u16 = 0x00;
const STATUS_CMD: u16 = 0x08;
const BM_CTL: u16 = 0x10;
/// BM_CTL on writes, BM_STATUS on reads.
const BM_STATUS: u16 = BM_CTL;
const HARD_RESET: u16 = 0x20;
const ID: u16 = 0x40;

// LEO_STATUS_* bits, in the high halfword of the PI word.
const DISK_CHANGE: u32 = 1 << 16;
const MECHANIC_ERROR: u32 = 1 << 17;
const HEAD_RETRACTED: u32 = 1 << 19;
const MOTOR_NOT_SPINNING: u32 = 1 << 20;
const RESET_STATE: u32 = 1 << 22;
const BUSY_STATE: u32 = 1 << 23;
const DISK_PRESENT: u32 = 1 << 24;
const MECHANIC_INTERRUPT: u32 = 1 << 25;
const POWER_ON: u32 = RESET_STATE | DISK_CHANGE | HEAD_RETRACTED | MOTOR_NOT_SPINNING;
/// LEO_BM_CTL_BLOCK and the LEO_BM_STATUS_BLOCK bit it shows as.
const BM_CTL_BLOCK: u32 = 1 << 25;
const BM_STATUS_BLOCK: u32 = 1 << 24;
/// LEO_BM_CTL_CLR_MECHANIC_INTR.
const CLEAR_MECHANIC_INTERRUPT: u32 = 1 << 24;
/// Cause bit 11, libultra's `CAUSE_IP4`, where the drive's line arrives.
const CAUSE_CARTRIDGE: u64 = 1 << 11;

/// A minimal MIPS encoder for the guest sequences.
#[derive(Default)]
struct Program(Vec<u32>);

impl Program {
    fn start() -> Self {
        Self::default()
            .lui(ASIC, 0xa500)
            .ori(ASIC, ASIC, 0x0500)
            .lui(IPL, 0xa600)
            .lui(PI, 0xa460)
            .lui(BUFFER, 0xa500)
    }

    fn push(mut self, word: u32) -> Self {
        self.0.push(word);
        self
    }

    fn lui(self, rt: u32, immediate: u16) -> Self {
        self.push((0x0f << 26) | (rt << 16) | u32::from(immediate))
    }

    fn ori(self, rt: u32, rs: u32, immediate: u16) -> Self {
        self.push((0x0d << 26) | (rs << 21) | (rt << 16) | u32::from(immediate))
    }

    fn li(self, rt: u32, value: u32) -> Self {
        self.lui(rt, (value >> 16) as u16).ori(rt, rt, value as u16)
    }

    fn sw(self, rt: u32, offset: u16, base: u32) -> Self {
        self.push((0x2b << 26) | (base << 21) | (rt << 16) | u32::from(offset))
    }

    fn lw(self, rt: u32, offset: u16, base: u32) -> Self {
        self.push((0x23 << 26) | (base << 21) | (rt << 16) | u32::from(offset))
    }

    /// `mtc0 rt, rd`.
    fn mtc0(self, rt: u32, rd: u32) -> Self {
        self.push(0x4080_0000 | (rt << 16) | (rd << 11))
    }

    /// `mfc0 rt, Cause`.
    fn cause(self, rt: u32) -> Self {
        self.push(0x4000_0000 | (rt << 16) | (13 << 11))
    }

    /// Store `value` to an RCP register.
    fn set(self, value: u32, offset: u16, base: u32) -> Self {
        self.li(VALUE, value).sw(VALUE, offset, base)
    }

    /// Store `value` through the PI, then load the same address so that the
    /// next store finds the bus idle.
    fn store(self, value: u32, offset: u16, base: u32) -> Self {
        self.li(VALUE, value)
            .sw(VALUE, offset, base)
            .lw(0, offset, base)
    }

    /// Issue a drive command with `data` in ASIC_DATA, as libleo does, and
    /// poll ASIC_STATUS until the drive is no longer busy.
    fn command(self, command: u16, data: u16) -> Self {
        self.store(u32::from(data) << 16, DATA, ASIC)
            .store(u32::from(command) << 16, STATUS_CMD, ASIC)
            .wait_while_busy()
    }

    fn wait_while_busy(self) -> Self {
        self.lui(MASK, (BUSY_STATE >> 16) as u16)
            .lw(VALUE, STATUS_CMD, ASIC)
            .push((MASK << 21) | (VALUE << 16) | (VALUE << 11) | 0x24) // and t2, t3, t2
            .push((0x05 << 26) | (VALUE << 21) | 0xfffd) // bne t2, zero, -3
            .push(0)
    }

    /// Poll PI_STATUS until the DMA finishes.
    fn wait_for_pi(self) -> Self {
        self.lw(VALUE, 0x10, PI)
            .push((0x0c << 26) | (VALUE << 21) | (VALUE << 16) | 1) // andi t2, t2, 1
            .push((0x05 << 26) | (VALUE << 21) | 0xfffd) // bne t2, zero, -3
            .push(0)
    }
}

/// A 4 MiB IPL with the 64DD header word and two marker words.
fn ipl_bytes() -> Vec<u8> {
    let mut bytes = vec![0; pinch64_core::DISK_DRIVE_IPL_BYTES];
    bytes[..4].copy_from_slice(&0x8027_0740u32.to_be_bytes());
    bytes[4..8].copy_from_slice(b"WORD");
    let end = bytes.len();
    bytes[end - 4..].copy_from_slice(b"LAST");
    bytes
}

/// A console with the drive and `program` in RDRAM at the entry.
fn machine_with(ipl: Vec<u8>, program: &Program) -> Machine {
    let ipl = DiskDriveIpl::new(Arc::from(ipl)).unwrap();
    let mut machine = Machine::load_disk_drive_test_program(ipl, ENTRY).unwrap();
    let base = ENTRY.0 as u32 & 0x1fff_ffff;
    for (index, byte) in program
        .0
        .iter()
        .copied()
        .flat_map(u32::to_be_bytes)
        .enumerate()
    {
        machine
            .record_test_write(PhysicalAddress(base + index as u32), byte)
            .unwrap();
    }
    machine
}

fn machine(program: &Program) -> Machine {
    machine_with(ipl_bytes(), program)
}

fn run(machine: &mut Machine, budget: u64) -> ExecutionExit {
    machine
        .run(RunRequest {
            stop_at: None,
            instruction_budget: budget,
            event_at: None,
        })
        .exit
}

/// Run until the guest reaches the word after the program.
fn run_program(machine: &mut Machine, program: &Program) {
    let end = VirtualAddress(ENTRY.0 + 4 * program.0.len() as u64);
    let exit = machine
        .run(RunRequest {
            stop_at: Some(end),
            instruction_budget: 1_000_000,
            event_at: None,
        })
        .exit;
    assert_eq!(
        exit,
        ExecutionExit::ReachedPc,
        "{:x?}",
        machine.observe_cpu().pc
    );
}

fn register(machine: &Machine, index: u8) -> u32 {
    machine.observe_cpu().register(index).unwrap() as u32
}

fn cause(machine: &Machine, index: u8) -> u64 {
    machine.observe_cpu().register(index).unwrap()
}

#[test]
fn an_ipl_must_be_4_mib_with_the_64dd_header() {
    let mut bytes = ipl_bytes();
    bytes.pop();
    assert!(matches!(
        DiskDriveIpl::new(Arc::from(bytes)),
        Err(DiskDriveIplError::Size(_))
    ));
    let mut bytes = ipl_bytes();
    // A cartridge's header word, byte-swapped as a v64 dump would hold it.
    bytes[..4].copy_from_slice(&[0x37, 0x80, 0x40, 0x12]);
    assert!(matches!(
        DiskDriveIpl::new(Arc::from(bytes)),
        Err(DiskDriveIplError::Signature([0x37, 0x80, 0x40, 0x12]))
    ));
}

#[test]
fn an_ipl_whose_ipl3_no_drive_cic_accepts_does_not_boot() {
    let ipl = DiskDriveIpl::new(Arc::from(ipl_bytes())).unwrap();
    assert!(matches!(
        Machine::start_disk_drive_ipl3(ipl, None),
        Err(Ipl3BootError::DiskDriveChecksumMismatch { .. })
    ));
}

#[test]
fn the_powered_on_drive_reports_no_disk_and_its_ipl_is_read_only() {
    let program = Program::start()
        .lw(16, STATUS_CMD, ASIC)
        .lw(17, ID, ASIC)
        .lw(18, 0, IPL)
        .lw(19, 4, IPL)
        .li(20, 0xa63f_fffc)
        .lw(20, 0, 20)
        .store(0x1234_5678, 4, IPL) // a store to the ROM is ignored
        .lw(21, 4, IPL);
    let mut machine = machine(&program);
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 16), POWER_ON);
    assert_eq!(register(&machine, 16) & DISK_PRESENT, 0);
    assert_eq!(register(&machine, 17), 0x0003_0000);
    assert_eq!(register(&machine, 18), 0x8027_0740);
    assert_eq!(register(&machine, 19), u32::from_be_bytes(*b"WORD"));
    assert_eq!(register(&machine, 20), u32::from_be_bytes(*b"LAST"));
    assert_eq!(register(&machine, 21), u32::from_be_bytes(*b"WORD"));
}

#[test]
fn addresses_the_drive_does_not_decode_stay_open_bus() {
    let program = Program::start()
        .li(16, 0xa500_1230) // past the register window
        .lw(16, 0, 16)
        .li(17, 0xa640_0010) // past the IPL
        .lw(17, 0, 17)
        .li(18, 0xb000_0010) // the empty cartridge slot
        .lw(18, 0, 18);
    let mut machine = machine(&program);
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 16), 0x1230_1230);
    assert_eq!(register(&machine, 17), 0x0010_0010);
    assert_eq!(register(&machine, 18), 0x0010_0010);
}

#[test]
fn a_command_raises_the_cartridge_interrupt_until_bm_ctl_acknowledges_it() {
    let program = Program::start()
        .cause(15)
        .store(0, DATA, ASIC)
        .store(0x000a_0000, STATUS_CMD, ASIC) // READ_VERSION
        .lw(16, STATUS_CMD, ASIC) // still busy
        .wait_while_busy()
        .lw(17, STATUS_CMD, ASIC)
        .lw(18, DATA, ASIC)
        .cause(19)
        .store(CLEAR_MECHANIC_INTERRUPT, BM_CTL, ASIC)
        .lw(20, STATUS_CMD, ASIC)
        .cause(21)
        .command(0x000a, 1) // READ_VERSION with data bit 0 set
        .lw(22, DATA, ASIC);
    let mut machine = machine(&program);
    run_program(&mut machine, &program);
    assert_eq!(cause(&machine, 15) & CAUSE_CARTRIDGE, 0);
    assert_eq!(register(&machine, 16), POWER_ON | BUSY_STATE);
    assert_eq!(register(&machine, 17), POWER_ON | MECHANIC_INTERRUPT);
    assert_eq!(register(&machine, 18), 0x0114_0000);
    assert_eq!(cause(&machine, 19) & CAUSE_CARTRIDGE, CAUSE_CARTRIDGE);
    assert_eq!(register(&machine, 20), POWER_ON);
    assert_eq!(cause(&machine, 21) & CAUSE_CARTRIDGE, 0);
    assert_eq!(register(&machine, 22), 0x5300_0000);
}

#[test]
fn commands_that_need_a_disk_fail_until_the_next_command_clears_the_error() {
    let ack = |program: Program| program.store(CLEAR_MECHANIC_INTERRUPT, BM_CTL, ASIC);
    let program = ack(Program::start().command(0x0001, 0)) // READ_SEEK
        .lw(16, STATUS_CMD, ASIC);
    let program = ack(program.command(0x0020, 0)) // not a command
        .lw(17, STATUS_CMD, ASIC);
    let program = ack(program.command(0x0009, 0)) // CLEAR_RESET_FLAG
        .lw(18, STATUS_CMD, ASIC)
        .store(0x5555_0000, HARD_RESET, ASIC) // not the key
        .lw(19, STATUS_CMD, ASIC)
        .store(0xaaaa_0000, HARD_RESET, ASIC)
        .lw(20, STATUS_CMD, ASIC);
    let mut machine = machine(&program);
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 16), POWER_ON | MECHANIC_ERROR);
    assert_eq!(register(&machine, 17), POWER_ON | MECHANIC_ERROR);
    let stopped = HEAD_RETRACTED | MOTOR_NOT_SPINNING;
    assert_eq!(register(&machine, 18), stopped);
    assert_eq!(register(&machine, 19), stopped);
    assert_eq!(register(&machine, 20), POWER_ON);
}

#[test]
fn the_clock_starts_at_2000_and_keeps_what_the_guest_sets() {
    let program = Program::start()
        .command(0x0014, 0) // GET_RTC_MINUTE_SECOND first, as libleo does
        .lw(16, DATA, ASIC)
        .command(0x0013, 0) // day and hour
        .lw(17, DATA, ASIC)
        .command(0x0012, 0) // year and month
        .lw(18, DATA, ASIC)
        .command(0x000f, 0x9912)
        .command(0x0010, 0x3123)
        .command(0x0011, 0x5958)
        .command(0x0014, 0)
        .lw(19, DATA, ASIC)
        .command(0x0013, 0)
        .lw(20, DATA, ASIC)
        .command(0x0012, 0)
        .lw(21, DATA, ASIC);
    let mut machine = machine(&program);
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 16), 0x0000_0000);
    assert_eq!(register(&machine, 17), 0x0100_0000);
    assert_eq!(register(&machine, 18), 0x0001_0000);
    assert_eq!(register(&machine, 19), 0x5958_0000);
    assert_eq!(register(&machine, 20), 0x3123_0000);
    assert_eq!(register(&machine, 21), 0x9912_0000);
}

#[test]
fn pi_dma_copies_the_ipl_and_fills_and_drains_the_c2_buffer() {
    let program = Program::start()
        .set(0x0010_0000, 0x00, PI) // PI_DRAM_ADDR
        .set(0x0600_0000, 0x04, PI) // PI_CART_ADDR: the IPL
        .set(7, 0x0c, PI) // PI_WR_LEN: eight bytes to RDRAM
        .wait_for_pi()
        .li(16, 0xa010_0000)
        .lw(17, 0, 16)
        .lw(18, 4, 16)
        .set(0x0010_0000, 0x00, PI) // the DMA moved PI_DRAM_ADDR on
        .set(0x0500_0010, 0x04, PI) // PI_CART_ADDR: the C2 buffer
        .set(7, 0x08, PI) // PI_RD_LEN: eight bytes from RDRAM
        .wait_for_pi()
        .lw(19, 0x10, BUFFER)
        .lw(20, 0x14, BUFFER)
        .store(0xcafe_f00d, 0x10, BUFFER)
        .set(0x0010_0010, 0x00, PI)
        .set(0x0500_0010, 0x04, PI)
        .set(3, 0x0c, PI) // back to RDRAM
        .wait_for_pi()
        .lw(21, 0x10, 16);
    let mut machine = machine(&program);
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 17), 0x8027_0740);
    assert_eq!(register(&machine, 18), u32::from_be_bytes(*b"WORD"));
    assert_eq!(register(&machine, 19), 0x8027_0740);
    assert_eq!(register(&machine, 20), u32::from_be_bytes(*b"WORD"));
    assert_eq!(register(&machine, 21), 0xcafe_f00d);
}

#[test]
fn a_snapshot_keeps_a_command_in_progress_and_needs_the_same_ipl() {
    let program = Program::start()
        .store(0x000a_0000, STATUS_CMD, ASIC)
        .wait_while_busy()
        .lw(16, DATA, ASIC)
        .cause(17);
    let mut machine = machine(&program);
    // Stop inside the busy poll.
    assert_eq!(run(&mut machine, 20), ExecutionExit::BudgetExhausted);
    assert_ne!(register(&machine, VALUE as u8), 0, "still busy");
    let snapshot = machine.snapshot();
    let digest = machine.state_digest();
    run_program(&mut machine, &program);
    let finished = machine.state_digest();

    let bytes = snapshot.to_bytes();
    let mut restored = self::machine(&program);
    let decoded = pinch64_core::Snapshot::from_bytes(&bytes, &restored).unwrap();
    restored.restore(&decoded);
    assert_eq!(restored.state_digest(), digest);
    run_program(&mut restored, &program);
    assert_eq!(restored.state_digest(), finished);
    assert_eq!(register(&restored, 16), 0x0114_0000);
    assert_eq!(cause(&restored, 17) & CAUSE_CARTRIDGE, CAUSE_CARTRIDGE);

    let mut other = ipl_bytes();
    other[8] ^= 1;
    let other = machine_with(other, &program);
    assert!(pinch64_core::Snapshot::from_bytes(&bytes, &other).is_err());
}

#[test]
fn hard_reset_drops_a_raised_interrupt() {
    let program = Program::start()
        .command(0x000a, 0)
        .cause(15)
        .store(0xaaaa_0000, HARD_RESET, ASIC)
        .lw(16, STATUS_CMD, ASIC)
        .cause(17);
    let mut machine = machine(&program);
    run_program(&mut machine, &program);
    assert_eq!(cause(&machine, 15) & CAUSE_CARTRIDGE, CAUSE_CARTRIDGE);
    assert_eq!(register(&machine, 16), POWER_ON);
    assert_eq!(cause(&machine, 17) & CAUSE_CARTRIDGE, 0);
}

#[test]
fn a_cause_write_keeps_the_line_and_an_enabled_line_interrupts_the_cpu() {
    // MIPS R4300i Cause: only IP0 and IP1 are writable.
    let program = Program::start()
        .command(0x000a, 0)
        .mtc0(0, 13)
        .cause(15)
        .li(VALUE, 0x0000_0801) // Status: IE and IM3 (Cause bit 11)
        .mtc0(VALUE, 12)
        .push(0)
        .push(0)
        .push(0);
    let mut machine = machine(&program);
    let end = VirtualAddress(ENTRY.0 + 4 * program.0.len() as u64);
    let exit = machine
        .run(RunRequest {
            stop_at: Some(end),
            instruction_budget: 1_000_000,
            event_at: None,
        })
        .exit;
    assert_eq!(exit, ExecutionExit::InterruptDelivered);
    assert_eq!(cause(&machine, 15) & CAUSE_CARTRIDGE, CAUSE_CARTRIDGE);
    assert_eq!(
        machine.observe_cpu().pc,
        VirtualAddress(0xffff_ffff_8000_0180)
    );
    let cause = machine.debug_registers().cause.unwrap();
    assert_eq!(cause & 0x7c, 0, "interrupt exception code");
    assert_eq!(u64::from(cause) & CAUSE_CARTRIDGE, CAUSE_CARTRIDGE);
}

#[test]
fn bm_status_shows_the_block_bit_written_to_bm_ctl() {
    let program = Program::start()
        .lw(16, BM_STATUS, ASIC)
        .store(BM_CTL_BLOCK, BM_CTL, ASIC)
        .lw(17, BM_STATUS, ASIC);
    let mut machine = machine(&program);
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 16), 0);
    assert_eq!(register(&machine, 17), BM_STATUS_BLOCK);
}

#[test]
fn a_reset_console_keeps_the_time_the_guest_set() {
    let set = Program::start()
        .command(0x000f, 0x2512)
        .command(0x0010, 0x3123)
        .command(0x0011, 0x5958);
    let mut before = machine(&set);
    run_program(&mut before, &set);
    let read = Program::start()
        .command(0x0012, 0)
        .lw(16, DATA, ASIC)
        .command(0x0013, 0)
        .lw(17, DATA, ASIC);
    let mut after = machine(&read);
    assert!(after.carry_disk_drive_clock_from(&before));
    run_program(&mut after, &read);
    assert_eq!(register(&after, 16), 0x2512_0000);
    assert_eq!(register(&after, 17), 0x3123_0000);
}

#[test]
fn a_narrow_store_to_the_empty_slot_drives_the_pi_bus() {
    // As on a cartridge console, a halfword store to unpopulated ROM space
    // only occupies the PI write latch (PI_STATUS IO busy, bit 1).
    let program = Program::start()
        .li(16, 0xb000_0000)
        .push((0x29 << 26) | (16 << 21)) // sh zero, 0(s0)
        .lw(17, 0x10, PI);
    let mut machine = machine(&program);
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 17) & 2, 2);
}
