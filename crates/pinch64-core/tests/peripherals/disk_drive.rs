// SPDX-License-Identifier: GPL-3.0-or-later

//! The 64DD drive with no cartridge, as its IPL sees it, without a disk
//! and with a synthetic one.
//!
//! Register addresses, the status and BM_CTL bits and the mechanism
//! interrupt acknowledge come from libultra's 64DD driver as decompiled in
//! ultralib (e24c836796df4bf520ff8b11a5c9d2cea3a66cbd): `piint.h` (`LEO_*`)
//! and `__osLeoInterrupt`, which receives the drive on Cause bit 11
//! (`CAUSE_IP4` in `R4300.h`, enabled by `OS_IM_CART`). Command results with no disk, the drive ID, the
//! clock commands and HARD_RESET's key follow ares's `n64/dd` comparator.
//! Open-bus values follow N64brew PI rev. 5761, as in `cartridge_bus.rs`.
//! With a disk, seeks, the motor and the buffer manager follow ares's
//! `drive.cpp`, `controller.cpp` and `io.cpp` at 99a40a4, except
//! mupen64plus's spin-up time; the disk's block layout follows
//! mupen64plus's `disk.c` at eb403312.

use pinch64_core::{
    DISK_IMAGE_BYTES, DiskDriveIpl, DiskDriveIplError, DiskImage, DiskWrites, ExecutionExit,
    Ipl3BootError, Machine, PhysicalAddress, RunRequest, VirtualAddress,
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
const FLAG: u32 = 14; // t6, scratch
const COUNT: u32 = 22; // s6, interrupts left
const OUTPUT: u32 = 23; // s7, where the next record goes

// ASIC register offsets from LEO_BASE_REG + 0x500.
const DATA: u16 = 0x00;
const STATUS_CMD: u16 = 0x08;
const CUR_TK: u16 = 0x0c;
const BM_CTL: u16 = 0x10;
const HOST_SECBYTE: u16 = 0x28;
/// The data sector buffer, from the C2 buffer's base.
const SECTOR_BUFFER: u16 = 0x400;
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
const BM_INTERRUPT: u32 = 1 << 26;
const BM_ERROR: u32 = 1 << 27;
const C2_TRANSFER: u32 = 1 << 28;
const DATA_REQUEST: u32 = 1 << 30;
const WRITE_PROTECT_ERROR: u32 = 1 << 18;
const MOTOR_STOPPED: u32 = HEAD_RETRACTED | MOTOR_NOT_SPINNING;
const POWER_ON: u32 = RESET_STATE | DISK_CHANGE | HEAD_RETRACTED | MOTOR_NOT_SPINNING;
/// LEO_BM_CTL_BLOCK and the LEO_BM_STATUS_BLOCK bit it shows as.
const BM_CTL_BLOCK: u32 = 1 << 25;
const BM_STATUS_BLOCK: u32 = 1 << 24;
/// LEO_BM_CTL_START, LEO_BM_CTL_MODE (read) and the running bit
/// LEO_BM_STATUS_RUNNING.
const BM_START: u32 = 1 << 31;
const BM_READ: u32 = 1 << 30;
const BM_RUNNING: u32 = 1 << 31;
/// LEO_BM_STATUS_ERROR.
const BM_STATUS_ERROR: u32 = 1 << 26;
/// LEO_BM_STATUS_C1SINGLE and C1DOUBLE.
const BM_C1_ERRORS: u32 = 3 << 21;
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
            .li(OUTPUT, RECORDS)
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

    fn and(self, rd: u32, rs: u32, rt: u32) -> Self {
        self.push((rs << 21) | (rt << 16) | (rd << 11) | 0x24)
    }

    fn addiu(self, rt: u32, rs: u32, immediate: i16) -> Self {
        self.push((0x09 << 26) | (rs << 21) | (rt << 16) | u32::from(immediate as u16))
    }

    /// Seek with `command` to the head and track in `data`, wait for the
    /// mechanism interrupt and acknowledge it.
    fn seek(self, command: u16, data: u16) -> Self {
        self.store(CLEAR_MECHANIC_INTERRUPT, BM_CTL, ASIC)
            .store(u32::from(data) << 16, DATA, ASIC)
            .store(u32::from(command) << 16, STATUS_CMD, ASIC)
            .wait_for_interrupt()
            .store(CLEAR_MECHANIC_INTERRUPT, BM_CTL, ASIC)
    }

    /// Call the idle stub with the cartridge interrupt enabled; the
    /// handler returns here. A seek takes up to a fifth of a second of
    /// guest time, which the idle loop skips.
    fn wait_for_interrupt(self) -> Self {
        self.li(VALUE, IDLE_STUB)
            .li(MASK, STATUS_IE_IM4)
            .push((VALUE << 21) | (31 << 11) | 0x09) // jalr ra, t2
            .push(0)
    }

    /// Clear the reset and disk-change flags and acknowledge the command.
    fn ready(self) -> Self {
        self.command(0x0009, 0)
            .store(CLEAR_MECHANIC_INTERRUPT, BM_CTL, ASIC)
    }

    /// For `count` BM interrupts, wait for one and record the ASIC_STATUS
    /// read that saw (and acknowledged) it, the sector buffer's first word and
    /// BM_STATUS at OUTPUT, after any earlier records. With `write`, store the countdown as the
    /// sector buffer's first word instead of reading it.
    fn sectors(self, count: u16, write: bool) -> Self {
        let program = self
            .li(COUNT, u32::from(count))
            .lui(MASK, (BM_INTERRUPT >> 16) as u16);
        let top = program.0.len();
        let program = program
            .lw(VALUE, STATUS_CMD, ASIC)
            .and(FLAG, VALUE, MASK)
            .push((0x04 << 26) | (FLAG << 21) | 0xfffd) // beq t6, zero, top
            .push(0)
            .sw(VALUE, 0, OUTPUT);
        let program = if write {
            program
                .sw(COUNT, SECTOR_BUFFER, BUFFER)
                .lw(0, SECTOR_BUFFER, BUFFER)
                .sw(COUNT, 4, OUTPUT)
        } else {
            program
                .lw(VALUE, SECTOR_BUFFER, BUFFER)
                .sw(VALUE, 4, OUTPUT)
        };
        let program = program
            .lw(VALUE, BM_STATUS, ASIC)
            .sw(VALUE, 8, OUTPUT)
            .addiu(OUTPUT, OUTPUT, 12)
            .addiu(COUNT, COUNT, -1);
        let back = top as i32 - program.0.len() as i32 - 1;
        program
            .push((0x05 << 26) | (COUNT << 21) | u32::from(back as i16 as u16)) // bne s6, zero, top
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

/// Status IE and IM4 (`OS_IM_CART`'s interrupt mask bit).
const STATUS_IE_IM4: u32 = 0x0801;
/// A cached idle loop that enables interrupts from t3, and the general
/// exception handler, which disables them again and returns to ra.
const IDLE_STUB: u32 = 0x8000_0200;
const IDLE_STUB_WORDS: [u32; 4] = [
    0x408b_6000, // mtc0 t3, Status
    0x0800_0081, // j 0x80000204
    0,
    0,
];
const HANDLER_WORDS: [u32; 4] = [
    0x4080_6000, // mtc0 zero, Status
    0x03e0_0008, // jr ra
    0,
    0,
];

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
    write_program(&mut machine, program);
    machine
}

/// Write `program` at the entry, with the exception handler and idle stub.
fn write_program(machine: &mut Machine, program: &Program) {
    for (base, words) in [
        (ENTRY.0 as u32 & 0x1fff_ffff, &program.0[..]),
        (0x180, &HANDLER_WORDS[..]),
        (IDLE_STUB & 0x1fff_ffff, &IDLE_STUB_WORDS[..]),
    ] {
        for (index, byte) in words.iter().copied().flat_map(u32::to_be_bytes).enumerate() {
            machine
                .record_test_write(PhysicalAddress(base + index as u32), byte)
                .unwrap();
        }
    }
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
/// Delivered interrupts continue the run; skipped idle loop iterations
/// count against the budget.
fn run_program(machine: &mut Machine, program: &Program) {
    run_to(machine, program.0.len());
}

/// Run until the guest reaches the program's word `index`.
fn run_to(machine: &mut Machine, index: usize) {
    let end = VirtualAddress(ENTRY.0 + 4 * index as u64);
    let mut exit;
    loop {
        exit = machine
            .run(RunRequest {
                stop_at: Some(end),
                instruction_budget: 300_000_000,
                event_at: None,
            })
            .exit;
        if exit != ExecutionExit::InterruptDelivered {
            break;
        }
    }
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
    assert!(after.carry_disk_drive_from(&before));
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

/// Where `Program::sectors` records, as KSEG1 and physical addresses.
const RECORDS: u32 = 0xa020_0000;
const RECORDS_PHYSICAL: u32 = 0x0020_0000;
/// A zone 0 block: 85 sectors of 232 bytes.
const ZONE_0_BLOCK: usize = 232 * 85;

/// A retail disk of type 0 with no defects. Its system area repeats a
/// valid record in LBAs 0, 1, 8 and 9, its disk ID blocks are blank, and
/// each sector `s` of LBAs 24 and 25 starts with the word `lba << 16 | s`.
fn disk_bytes() -> Vec<u8> {
    let mut record = [0u8; 0xe8];
    record[..4].copy_from_slice(&0xe848_d316u32.to_be_bytes());
    record[4] = 0x10;
    record[5] = 0x10;
    record[0x18..0x1c].fill(0xff);
    record[0x1c] = 0x80;
    let mut bytes = vec![0; DISK_IMAGE_BYTES];
    for lba in [0, 1, 8, 9] {
        let block = &mut bytes[lba * ZONE_0_BLOCK..(lba + 1) * ZONE_0_BLOCK];
        for sector in block.as_chunks_mut::<0xe8>().0 {
            *sector = record;
        }
    }
    for lba in [24, 25] {
        for sector in 0..85 {
            let at = lba * ZONE_0_BLOCK + sector * 232;
            bytes[at..at + 4].copy_from_slice(&((lba << 16 | sector) as u32).to_be_bytes());
        }
    }
    bytes
}

fn disk() -> DiskImage {
    DiskImage::new(Arc::from(disk_bytes())).unwrap()
}

fn machine_with_disk(program: &Program) -> Machine {
    let mut machine = machine(program);
    assert!(machine.insert_disk(disk()));
    machine
}

/// The `index`th record `Program::sectors` wrote: ASIC_STATUS, the
/// sector buffer word and BM_STATUS.
fn record(machine: &Machine, index: u32) -> [u32; 3] {
    [0, 4, 8].map(|offset| {
        machine
            .observe_word(PhysicalAddress(RECORDS_PHYSICAL + index * 12 + offset))
            .unwrap()
    })
}

/// A spinning drive with a disk, no other status bits.
const SPINNING: u32 = DISK_PRESENT;

#[test]
fn an_inserted_disk_is_present_and_a_seek_locks_onto_its_track() {
    let program = Program::start()
        .lw(16, STATUS_CMD, ASIC)
        .command(0x0009, 0) // CLEAR_RESET_FLAG
        .store(CLEAR_MECHANIC_INTERRUPT, BM_CTL, ASIC)
        .store(0x100c << 16, DATA, ASIC)
        .store(0x0001 << 16, STATUS_CMD, ASIC) // READ_SEEK head 1, track 12
        .wait_for_interrupt()
        .lw(17, STATUS_CMD, ASIC)
        .lw(18, CUR_TK, ASIC)
        .store(CLEAR_MECHANIC_INTERRUPT, BM_CTL, ASIC)
        .command(0x0001, 0x05d8) // one track past the last
        .lw(19, STATUS_CMD, ASIC)
        .lw(20, CUR_TK, ASIC)
        .command(0x0002, 0x0003) // WRITE_SEEK into type 0's read-only zone 0
        .lw(21, STATUS_CMD, ASIC)
        .command(0x0002, 0x01d1) // WRITE_SEEK to zone 3, rewritable
        .lw(22, STATUS_CMD, ASIC);
    let mut machine = machine_with_disk(&program);
    assert!(
        !machine.insert_disk(disk()),
        "the drive already holds a disk"
    );
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 16), POWER_ON | DISK_PRESENT);
    assert_eq!(register(&machine, 17), SPINNING | MECHANIC_INTERRUPT);
    assert_eq!(register(&machine, 18), 0x700c_0000);
    assert_eq!(
        register(&machine, 19),
        SPINNING | MECHANIC_INTERRUPT | MECHANIC_ERROR
    );
    assert_eq!(register(&machine, 20), 0x700c_0000, "a refused seek stays");
    assert_eq!(
        register(&machine, 21),
        SPINNING | MECHANIC_INTERRUPT | MECHANIC_ERROR | WRITE_PROTECT_ERROR
    );
    assert_eq!(register(&machine, 22), SPINNING | MECHANIC_INTERRUPT);
}

#[test]
fn the_motor_falls_to_standby_after_its_delay() {
    let program = Program::start()
        .ready()
        .command(0x0006, 0x0000) // SET_STANDBY: no delay
        .command(0x0007, 0x0100) // SET_SLEEP: disabled
        .seek(0x0001, 0x0001)
        .lw(16, STATUS_CMD, ASIC)
        .command(0x0004, 0) // SLEEP stops it
        .lw(17, STATUS_CMD, ASIC);
    let mut machine = machine_with_disk(&program);
    run_program(&mut machine, &program);
    // Standby retracts the heads and keeps the motor spinning.
    assert_eq!(register(&machine, 16), DISK_PRESENT | HEAD_RETRACTED);
    assert_eq!(
        register(&machine, 17),
        DISK_PRESENT | HEAD_RETRACTED | MOTOR_NOT_SPINNING | MECHANIC_INTERRUPT
    );
}

#[test]
fn the_buffer_manager_reads_sectors_and_blocks() {
    // LBA 24 is zone 0's track 12, block 0, and LBA 25 its block 1. LBA 12
    // is track 6, block 0, and LBA 13 its block 1.
    let program = Program::start()
        .ready()
        .seek(0x0001, 12)
        .store(231 << 16, HOST_SECBYTE, ASIC)
        .store(BM_START | BM_READ, BM_CTL, ASIC)
        .sectors(89, false)
        .lw(16, STATUS_CMD, ASIC)
        .lw(17, BM_STATUS, ASIC)
        // A block transfer from block 1 continues into block 0.
        .store(BM_START | BM_READ | BM_CTL_BLOCK | 0x5a << 16, BM_CTL, ASIC)
        .sectors(2 * 89, false)
        .seek(0x0001, 6)
        .store(BM_START | BM_READ | 0x5a << 16, BM_CTL, ASIC)
        .sectors(1, false)
        .store(BM_START | BM_READ, BM_CTL, ASIC)
        .sectors(1, false);
    let mut machine = machine_with_disk(&program);
    run_program(&mut machine, &program);
    let request = SPINNING | BM_INTERRUPT | DATA_REQUEST;
    for sector in 0..85 {
        assert_eq!(
            record(&machine, sector),
            [request, 24 << 16 | sector, BM_RUNNING],
            "sector {sector}"
        );
    }
    // Three C2 sectors pass without a request; the last asks for the C2
    // transfer and stops the buffer manager.
    for step in 85..88 {
        assert_eq!(
            record(&machine, step),
            [SPINNING | BM_INTERRUPT, 24 << 16 | 84, BM_RUNNING]
        );
    }
    assert_eq!(
        record(&machine, 88),
        [SPINNING | BM_INTERRUPT | C2_TRANSFER, 24 << 16 | 84, 0]
    );
    assert_eq!(register(&machine, 16), SPINNING | C2_TRANSFER);
    assert_eq!(register(&machine, 17), 0);

    let block = |step: u32| record(&machine, 89 + step);
    assert_eq!(block(0), [request, 25 << 16, BM_RUNNING | BM_STATUS_BLOCK]);
    // The first block's last C2 sector clears BLOCK and keeps running.
    assert_eq!(
        block(88),
        [
            SPINNING | BM_INTERRUPT | C2_TRANSFER,
            25 << 16 | 84,
            BM_RUNNING
        ]
    );
    assert_eq!(block(89), [request, 24 << 16, BM_RUNNING]);
    assert_eq!(block(89 + 84), [request, 24 << 16 | 84, BM_RUNNING]);
    assert_eq!(block(2 * 89 - 1)[2], 0);

    // A retail drive reads LBA 12 with C1 errors.
    assert_eq!(record(&machine, 3 * 89)[2], BM_RUNNING, "LBA 13 reads");
    assert_eq!(record(&machine, 3 * 89 + 1)[2], BM_RUNNING | BM_C1_ERRORS);
}

#[test]
fn a_snapshot_taken_during_a_block_transfer_resumes_it() {
    let program = Program::start()
        .ready()
        .seek(0x0001, 12)
        .store(231 << 16, HOST_SECBYTE, ASIC)
        .store(BM_START | BM_READ | BM_CTL_BLOCK | 0x5a << 16, BM_CTL, ASIC)
        .sectors(2 * 89, false);
    let mut machine = machine_with_disk(&program);
    // Stop once the first block is about half read.
    for runs in 0.. {
        if record(&machine, 40)[0] != 0 {
            break;
        }
        assert!(runs < 100_000, "sector 40 never arrives");
        // Delivered interrupts end a run early too.
        let exit = run(&mut machine, 500);
        assert!(matches!(
            exit,
            ExecutionExit::BudgetExhausted | ExecutionExit::InterruptDelivered
        ));
    }
    assert_eq!(record(&machine, 84), [0; 3], "the first block still reads");
    let bytes = machine.snapshot().to_bytes();
    let digest = machine.state_digest();
    run_program(&mut machine, &program);
    let finished = machine.state_digest();

    let mut restored = machine_with_disk(&program);
    let decoded = pinch64_core::Snapshot::from_bytes(&bytes, &restored).unwrap();
    restored.restore(&decoded);
    assert_eq!(restored.state_digest(), digest);
    run_program(&mut restored, &program);
    assert_eq!(restored.state_digest(), finished);
    let request = SPINNING | BM_INTERRUPT | DATA_REQUEST;
    // The first block keeps BLOCK set until its last C2 sector.
    for (step, lba, block) in [(0, 25, BM_STATUS_BLOCK), (89, 24, 0)] {
        for sector in 0..85 {
            assert_eq!(
                record(&restored, step + sector),
                [request, lba << 16 | sector, BM_RUNNING | block],
                "LBA {lba} sector {sector}"
            );
        }
    }
    assert_eq!(record(&restored, 2 * 89 - 1)[2], 0, "the transfer ends");
}

#[test]
fn written_sectors_survive_a_console_reset_and_a_snapshot() {
    // Zone 3 starts at track 0x1d1 and is rewritable on a type 0 disk;
    // its first LBA, 0x5a2, is block 1 there. Sectors are 192 bytes.
    let write = Program::start()
        .ready()
        .seek(0x0002, 0x01d1)
        .store(191 << 16, HOST_SECBYTE, ASIC)
        .store(BM_START | 0x5a << 16, BM_CTL, ASIC)
        .sectors(86, true)
        .lw(16, BM_STATUS, ASIC);
    let mut before = machine_with_disk(&write);
    run_program(&mut before, &write);
    // The first 85 steps request a sector; the 86th writes the last.
    assert_eq!(
        record(&before, 0)[0],
        SPINNING | BM_INTERRUPT | DATA_REQUEST
    );
    assert_eq!(
        record(&before, 84)[0],
        SPINNING | BM_INTERRUPT | DATA_REQUEST
    );
    assert_eq!(record(&before, 85)[0], SPINNING | BM_INTERRUPT);
    assert_eq!(register(&before, 16), 0);

    let read = Program::start()
        .ready()
        .seek(0x0001, 0x01d1)
        .store(191 << 16, HOST_SECBYTE, ASIC)
        .store(BM_START | BM_READ | 0x5a << 16, BM_CTL, ASIC)
        .sectors(85, false);
    let mut after = machine_with_disk(&read);
    assert!(after.carry_disk_drive_from(&before));
    let snapshot = after.snapshot().to_bytes();
    let carried = after.state_digest();
    run_program(&mut after, &read);
    // Sector s holds the countdown stored at step s: 86 - s.
    for sector in 0..85 {
        assert_eq!(record(&after, sector)[1], 86 - sector, "sector {sector}");
    }

    // A snapshot keeps the written blocks.
    let mut restored = machine_with_disk(&read);
    let decoded = pinch64_core::Snapshot::from_bytes(&snapshot, &restored).unwrap();
    restored.restore(&decoded);
    assert_eq!(restored.state_digest(), carried);

    // The written image changes one block's span and holds the writes for
    // a fresh drive, while the inserted image stays as it was.
    let (written, blocks) = before.written_disk_image().unwrap();
    assert_eq!(blocks, 1);
    let original = disk_bytes();
    let changed: Vec<_> = (0..original.len())
        .filter(|&at| written[at] != original[at])
        .collect();
    assert!(!changed.is_empty());
    assert!(changed.last().unwrap() - changed[0] < 192 * 85);
    assert_eq!(before.disk_image().unwrap().sha256(), disk().sha256());
    let mut reloaded = machine(&read);
    assert!(reloaded.insert_disk(DiskImage::new(Arc::from(written)).unwrap()));
    run_program(&mut reloaded, &read);
    for sector in 0..85 {
        assert_eq!(record(&reloaded, sector)[1], 86 - sector, "sector {sector}");
    }
    assert_eq!(reloaded.written_disk_image().unwrap().1, 0);

    // Taken out with its writes beside it, the disk goes back in as the
    // same disk: the earlier snapshot, taken with it inserted, restores.
    let (taken, writes) = before.take_disk().unwrap();
    assert_eq!(taken.sha256(), disk().sha256());
    assert_eq!(writes.len(), 1);
    assert!(before.disk_image().is_none());
    let file = writes.to_file(&taken);
    let mut resumed = machine(&read);
    assert!(resumed.insert_disk_with_writes(taken.clone(), DiskWrites::default()));
    assert!(
        !resumed.insert_disk_with_writes(taken.clone(), writes.clone()),
        "occupied"
    );
    let (again, none) = resumed.take_disk().unwrap();
    assert!(none.is_empty());
    assert!(resumed.insert_disk_with_writes(again, DiskWrites::from_file(&taken, &file).unwrap()));
    assert_eq!(resumed.disk_writes(), Some(&writes));
    let decoded = pinch64_core::Snapshot::from_bytes(&snapshot, &resumed).unwrap();
    resumed.restore(&decoded);
    assert_eq!(resumed.state_digest(), carried);

    // A disk written in an earlier session resumes with its writes before
    // the console runs.
    let mut later = machine_with_disk(&read);
    assert!(later.set_disk_writes(writes));
    run_program(&mut later, &read);
    for sector in 0..85 {
        assert_eq!(record(&later, sector)[1], 86 - sector, "sector {sector}");
    }
    // Once it has run, the disk would change under the guest.
    assert!(!later.set_disk_writes(DiskWrites::default()));
}

#[test]
fn a_snapshot_needs_the_same_disk() {
    let program = Program::start();
    let machine = machine_with_disk(&program);
    let bytes = machine.snapshot().to_bytes();
    let mut other = disk_bytes();
    other[30 * ZONE_0_BLOCK] ^= 1;
    let mut different = self::machine(&program);
    assert!(different.insert_disk(DiskImage::new(Arc::from(other)).unwrap()));
    assert!(pinch64_core::Snapshot::from_bytes(&bytes, &different).is_err());
    assert!(pinch64_core::Snapshot::from_bytes(&bytes, &self::machine(&program)).is_err());
    assert!(pinch64_core::Snapshot::from_bytes(&bytes, &machine_with_disk(&program)).is_ok());
}

#[test]
fn an_ejected_disk_stops_the_drive_and_another_reports_a_change() {
    // Eject during a buffer-manager write; the written sector leaves with
    // the disk. Zone 3's first LBA, 0x5a2, is rewritable on a type 0 disk.
    let writing = Program::start()
        .ready()
        .seek(0x0002, 0x01d1)
        .store(191 << 16, HOST_SECBYTE, ASIC)
        .store(BM_START | 0x5a << 16, BM_CTL, ASIC)
        .sectors(10, true);
    let ejected = writing.0.len();
    // The buffer manager stopped with an error; a seek finds no disk.
    let empty = writing
        .lw(16, STATUS_CMD, ASIC)
        .lw(17, BM_STATUS, ASIC)
        .command(0x0001, 0x0001)
        .lw(18, STATUS_CMD, ASIC)
        .store(CLEAR_MECHANIC_INTERRUPT, BM_CTL, ASIC);
    let inserted = empty.0.len();
    // A seek that is still moving when its disk leaves fails.
    let started = empty.store(0x0003 << 16, STATUS_CMD, ASIC); // RECALIBRATION
    let moving = started.0.len();
    let failed = started.wait_for_interrupt().lw(19, STATUS_CMD, ASIC).store(
        CLEAR_MECHANIC_INTERRUPT,
        BM_CTL,
        ASIC,
    );
    let reinserted = failed.0.len();
    // The next disk is present and changed until CLEAR_CHANGE_FLAG.
    let program = failed
        .lw(20, STATUS_CMD, ASIC)
        .command(0x0008, 0)
        .seek(0x0001, 12)
        .lw(21, STATUS_CMD, ASIC);
    let mut machine = machine_with_disk(&program);
    run_to(&mut machine, ejected);
    let (written, blocks) = machine.eject_disk().unwrap();
    assert_eq!(blocks, 1);
    assert_ne!(written, disk_bytes());
    assert!(machine.disk_image().is_none());
    assert!(machine.eject_disk().is_none(), "the drive is empty");
    // A snapshot of the empty drive needs an empty drive.
    let snapshot = machine.snapshot().to_bytes();
    assert!(pinch64_core::Snapshot::from_bytes(&snapshot, &machine_with_disk(&program)).is_err());
    assert!(pinch64_core::Snapshot::from_bytes(&snapshot, &self::machine(&program)).is_ok());

    run_to(&mut machine, inserted);
    // The last sector's data request stays, as in ares.
    const STOPPED: u32 = MOTOR_STOPPED | BM_ERROR | DATA_REQUEST;
    assert_eq!(register(&machine, 16), STOPPED);
    assert_eq!(register(&machine, 17), BM_STATUS_ERROR);
    assert_eq!(
        register(&machine, 18),
        STOPPED | MECHANIC_INTERRUPT | MECHANIC_ERROR
    );
    let mut other = disk_bytes();
    other[30 * ZONE_0_BLOCK] ^= 1;
    assert!(machine.insert_disk(DiskImage::new(Arc::from(other)).unwrap()));
    run_to(&mut machine, moving);
    assert_eq!(machine.eject_disk().unwrap().1, 0, "the disk is unwritten");
    run_to(&mut machine, reinserted);
    assert_eq!(
        register(&machine, 19),
        STOPPED | MECHANIC_INTERRUPT | MECHANIC_ERROR | DISK_CHANGE
    );
    assert!(machine.insert_disk(disk()));
    run_program(&mut machine, &program);
    assert_eq!(
        register(&machine, 20),
        STOPPED | MECHANIC_ERROR | DISK_PRESENT | DISK_CHANGE
    );
    assert_eq!(register(&machine, 21), SPINNING | BM_ERROR | DATA_REQUEST);
    assert_eq!(machine.written_disk_image().unwrap().1, 0);
}

/// A console booting a cartridge whose code jumps to `program` in RDRAM.
fn cartridge_machine(program: &Program) -> Machine {
    let jump = Program::default()
        .li(VALUE, ENTRY.0 as u32)
        .push(0x0140_0008)
        .push(0); // jr t2
    let mut bytes = vec![0; 0x1000];
    bytes[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    bytes.extend(jump.0.iter().copied().flat_map(u32::to_be_bytes));
    let cartridge = pinch64_core::CartridgeImage::from_bytes(bytes).unwrap();
    let entry = VirtualAddress(0xffff_ffff_b000_1000);
    let mut machine = Machine::load_cartridge_test_program(cartridge, entry).unwrap();
    write_program(&mut machine, program);
    machine
}

#[test]
fn a_cartridge_console_finds_an_attached_drive_and_its_disk() {
    // The cartridge, the drive's registers and its IPL decode side by side;
    // a command still answers on Cause bit 11.
    let program = Program::start()
        .lw(16, STATUS_CMD, ASIC)
        .lw(17, 0, IPL)
        .li(18, 0xb000_0000)
        .lw(18, 0, 18)
        .command(0x0009, 0) // CLEAR_RESET_FLAG
        .cause(19);
    let ipl = || DiskDriveIpl::new(Arc::from(ipl_bytes())).unwrap();
    let mut machine = cartridge_machine(&program);
    assert!(machine.disk_image().is_none());
    assert!(machine.attach_disk_drive(ipl()));
    assert!(!machine.attach_disk_drive(ipl()), "one drive");
    assert!(machine.insert_disk(disk()));
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 16), POWER_ON | DISK_PRESENT);
    assert_eq!(register(&machine, 17), 0x8027_0740);
    assert_eq!(register(&machine, 18), 0x8037_1240);
    assert_ne!(cause(&machine, 19) & CAUSE_CARTRIDGE, 0);
    assert!(machine.cartridge_image().is_some());
    assert!(machine.disk_image().is_some());
}

#[test]
fn a_drive_attaches_only_before_guest_time_starts() {
    let mut machine = cartridge_machine(&Program::start());
    assert_eq!(run(&mut machine, 2), ExecutionExit::BudgetExhausted);
    let ipl = DiskDriveIpl::new(Arc::from(ipl_bytes())).unwrap();
    assert!(!machine.attach_disk_drive(ipl.clone()));
    assert!(machine.disk_drive_ipl().is_none());
    // A drive console's IPL3 needs no second drive, and a test console with
    // no cartridge takes none.
    let mut drive = machine_with(ipl_bytes(), &Program::start());
    assert!(!drive.attach_disk_drive(ipl.clone()));
    let mut empty =
        Machine::load_kernel_test_program(PhysicalAddress(0x1000), ENTRY, &[0; 4]).unwrap();
    assert!(!empty.attach_disk_drive(ipl));
}
