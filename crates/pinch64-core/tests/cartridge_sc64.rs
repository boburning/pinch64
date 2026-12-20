// SPDX-License-Identifier: GPL-3.0-or-later

//! SummerCart64 registers, data buffer and virtual SD card behind the PI.
//!
//! The expected register layout, KEY sequences, command results and error
//! codes come from the pinned SummerCart64 sources
//! (a1e7996d2cbece686820a5c785029c68514f17b0): `docs/01_memory_map.md`,
//! `docs/02_n64_commands.md`, `fw/rtl/n64/n64_cfg.sv`, `fw/rtl/n64/n64_pi.sv`
//! and `sw/controller/src/cfg.c` and `sd.c`. The guest sequences follow
//! libdragon's libcart `sc_*` driver at e356bf3: unlock, SD init, sector set,
//! read into the buffer at 0x1FFE0000, then PI DMA to RDRAM.

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RunRequest, Sc64AttachError,
    Sc64UsbPacket, SdCardImage, SdCardImageError, SdCardWrites, SdCardWritesError, VirtualAddress,
};
use std::sync::Arc;

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const DESTINATION: u32 = 0x0010_0000;

// Registers used by the guest programs.
const T0: u32 = 8; // 0xBFFF0000, the register file
const T1: u32 = 9; // 0xBFFE0000, the data buffer
const T2: u32 = 10; // scratch value
const PI: u32 = 11; // 0xA4600000

/// A minimal MIPS encoder for the guest sequences.
#[derive(Default)]
struct Program(Vec<u32>);

impl Program {
    fn lui(mut self, rt: u32, immediate: u16) -> Self {
        self.0
            .push((0x0f << 26) | (rt << 16) | u32::from(immediate));
        self
    }

    fn ori(mut self, rt: u32, rs: u32, immediate: u16) -> Self {
        self.0
            .push((0x0d << 26) | (rs << 21) | (rt << 16) | u32::from(immediate));
        self
    }

    /// Load a 32-bit constant into `rt`.
    fn li(self, rt: u32, value: u32) -> Self {
        self.lui(rt, (value >> 16) as u16).ori(rt, rt, value as u16)
    }

    fn sw(mut self, rt: u32, offset: u16, base: u32) -> Self {
        self.0
            .push((0x2b << 26) | (base << 21) | (rt << 16) | u32::from(offset));
        self
    }

    fn lw(mut self, rt: u32, offset: u16, base: u32) -> Self {
        self.0
            .push((0x23 << 26) | (base << 21) | (rt << 16) | u32::from(offset));
        self
    }

    /// Store `value` through the PI, then load the same address so that the
    /// next store finds the bus idle, as libdragon's `io_write` polling does.
    fn store(self, value: u32, offset: u16, base: u32) -> Self {
        self.li(T2, value).sw(T2, offset, base).lw(0, offset, base)
    }

    /// Write the two command arguments and the command, as `__sc_sync` users do.
    fn command(self, command: u8, data0: u32, data1: u32) -> Self {
        self.store(data0, 4, T0)
            .store(data1, 8, T0)
            .store(u32::from(command), 0, T0)
    }

    /// Poll PI_STATUS until the DMA finishes.
    fn wait_for_pi(mut self) -> Self {
        self = self.lw(T2, 0x10, PI);
        self.0.push((0x0c << 26) | (T2 << 21) | (T2 << 16) | 1); // andi t2, t2, 1
        self.0.push((0x05 << 26) | (T2 << 21) | 0xfffd); // bne t2, zero, -3
        self.0.push(0); // nop
        self
    }

    fn unlock(self) -> Self {
        self.store(0, 0x10, T0)
            .store(0x5f55_4e4c, 0x10, T0)
            .store(0x4f43_4b5f, 0x10, T0)
    }

    fn start() -> Self {
        Self::default()
            .lui(T0, 0xbfff)
            .lui(T1, 0xbffe)
            .lui(PI, 0xa460)
    }

    fn len(&self) -> u64 {
        self.0.len() as u64
    }
}

/// A cartridge with a SummerCart64 board whose entry jumps to the program
/// written at RDRAM 0.
fn machine(program: &Program, card: Option<SdCardImage>) -> Machine {
    let mut machine = bare_machine(program);
    machine.attach_sc64(card).unwrap();
    machine
}

/// The same cartridge and program without the board.
fn bare_machine(program: &Program) -> Machine {
    let mut rom = vec![0; 0x1000];
    rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    // lui t0, $a000; jr t0; nop
    rom.extend(
        [0x3c08_a000u32, 0x0100_0008, 0]
            .into_iter()
            .flat_map(u32::to_be_bytes),
    );
    let cartridge = CartridgeImage::from_bytes(rom).unwrap();
    let mut machine = Machine::load_cartridge_test_program(cartridge, ENTRY).unwrap();
    for (index, byte) in program
        .0
        .iter()
        .copied()
        .flat_map(u32::to_be_bytes)
        .enumerate()
    {
        machine
            .record_test_write(PhysicalAddress(index as u32), byte)
            .unwrap();
    }
    machine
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

/// Run the jump from the ROM entry and then the whole program.
fn run_program(machine: &mut Machine, program: &Program) {
    assert_eq!(
        run(machine, 3 + program.len()),
        ExecutionExit::BudgetExhausted
    );
}

/// Four sectors, each filled with its own index and a marker.
fn card() -> SdCardImage {
    let mut bytes = vec![0; 4 * 512];
    for (sector, chunk) in bytes.chunks_mut(512).enumerate() {
        for (index, byte) in chunk.iter_mut().enumerate() {
            *byte = (sector as u8) ^ (index as u8);
        }
        chunk[..4].copy_from_slice(b"SECT");
        chunk[4] = sector as u8;
    }
    SdCardImage::new(Arc::from(bytes)).unwrap()
}

fn register(machine: &Machine, index: u8) -> u32 {
    machine.observe_cpu().register(index).unwrap() as u32
}

#[test]
fn the_registers_answer_only_between_the_key_sequences() {
    let program = Program::start()
        .lw(12, 0x0c, T0) // locked: open bus
        .unlock()
        .lw(13, 0x0c, T0) // IDENTIFIER
        .lw(14, 0x00, T0) // SCR: both always-on interrupt masks
        .store(0xffff_ffff, 0x10, T0) // lock
        .lw(15, 0x0c, T0);
    let mut machine = machine(&program, None);
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 12), 0x000c_000c);
    assert_eq!(register(&machine, 13), u32::from_be_bytes(*b"SCv2"));
    assert_eq!(register(&machine, 14), 0x1400_0000);
    assert_eq!(register(&machine, 15), 0x000c_000c);
}

#[test]
fn a_wrong_key_halfword_restarts_the_unlock_sequence() {
    let program = Program::start()
        .store(0x5f55_0000, 0x10, T0) // first halfword, then a mismatch
        .store(0x4f43_4b5f, 0x10, T0) // the second half of the sequence alone
        .lw(12, 0x0c, T0)
        .unlock()
        .lw(13, 0x0c, T0);
    let mut machine = machine(&program, None);
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 12), 0x000c_000c);
    assert_eq!(register(&machine, 13), u32::from_be_bytes(*b"SCv2"));
}

#[test]
fn only_two_consecutive_ffff_halfwords_lock_and_locking_keeps_the_results() {
    let program = Program::start()
        .unlock()
        .command(b'v', 0, 0)
        .store(0xffff_0000, 0x10, T0) // FFFF, then a halfword that disarms
        .store(0x0000_ffff, 0x10, T0) // a lone FFFF arms again
        .lw(12, 0x0c, T0)
        .store(0xffff_ffff, 0x10, T0) // two in a row lock
        .lw(13, 0x0c, T0)
        .unlock()
        .lw(14, 4, T0)
        .lw(15, 0, T0);
    let mut machine = machine(&program, None);
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 12), u32::from_be_bytes(*b"SCv2"));
    assert_eq!(register(&machine, 13), 0x000c_000c);
    // IDENTIFIER_GET's result survives the lock (cfg_wdata is untouched).
    assert_eq!(register(&machine, 14), u32::from_be_bytes(*b"SCv2"));
    assert_eq!(register(&machine, 15), 0x1400_0076);
}

#[test]
fn identifier_version_and_configuration_commands_reply_like_firmware_2_20_2() {
    let program = Program::start()
        .unlock()
        .command(b'v', 0, 0x1234)
        .lw(12, 4, T0)
        .lw(13, 8, T0)
        .command(b'V', 0, 0)
        .lw(14, 4, T0)
        .lw(15, 8, T0)
        .command(b'C', 1, 1) // ROM_WRITE_ENABLE on, previous value 0
        .lw(16, 8, T0)
        .command(b'c', 1, 0) // reads back the unshifted SCR bit
        .lw(17, 8, T0)
        .command(b'C', 1, 0)
        .command(b'c', 6, 0) // SAVE_TYPE: no save board
        .lw(18, 8, T0)
        .command(b'c', 15, 0) // no such option
        .lw(19, 0, T0)
        .lw(20, 4, T0)
        .lw(21, 8, T0)
        .command(b'z', 0, 0) // no such command
        .lw(22, 4, T0);
    let mut machine = machine(&program, None);
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 12), u32::from_be_bytes(*b"SCv2"));
    assert_eq!(register(&machine, 13), 0x1234);
    assert_eq!(register(&machine, 14), (2 << 16) | 20);
    assert_eq!(register(&machine, 15), 2);
    assert_eq!(register(&machine, 16), 0);
    assert_eq!(register(&machine, 17), 4);
    assert_eq!(register(&machine, 18), 0);
    // CMD_ERROR, both interrupt masks and the command; error type CFG,
    // INVALID_ID, and zero in DATA1.
    assert_eq!(register(&machine, 19), 0x5400_0063);
    assert_eq!(register(&machine, 20), 0x0100_0004);
    assert_eq!(register(&machine, 21), 0);
    assert_eq!(register(&machine, 22), 0x0100_0001);
}

/// The libcart read path: SD init, sector set, read two sectors into the
/// buffer, then PI DMA them to RDRAM.
fn read_program() -> Program {
    Program::start()
        .unlock()
        .command(b'i', 0, 1) // SD_OP_INIT
        .lw(12, 0, T0)
        .command(b'i', 0, 2) // SD_OP_GET_STATUS
        .lw(13, 8, T0)
        .command(b'I', 1, 0)
        .command(b's', 0x1ffe_0000, 2)
        .lw(14, 0, T0)
        .lw(15, 0, T1) // first word of sector 1
        .lw(16, 0x204, T1) // marker word of sector 2
        .li(T2, DESTINATION)
        .sw(T2, 0x00, PI) // PI_DRAM_ADDR
        .li(T2, 0x1ffe_0000)
        .sw(T2, 0x04, PI) // PI_CART_ADDR
        .li(T2, 1024 - 1)
        .sw(T2, 0x0c, PI) // PI_WR_LEN: buffer to RDRAM
}

#[test]
fn sd_sectors_reach_rdram_through_the_data_buffer() {
    let program = read_program();
    let image = card();
    let mut machine = machine(&program, Some(image.clone()));
    run_program(&mut machine, &program);
    // Finish the DMA.
    assert_eq!(run(&mut machine, 20_000), ExecutionExit::BudgetExhausted);
    assert_eq!(register(&machine, 12), 0x1400_0069);
    // Inserted, initialized, high capacity, 50 MHz.
    assert_eq!(register(&machine, 13), 0b1111);
    assert_eq!(register(&machine, 14), 0x1400_0073);
    assert_eq!(register(&machine, 15), u32::from_be_bytes(*b"SECT"));
    assert_eq!(register(&machine, 16) >> 24, 2);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(DESTINATION), 1024),
        Some(&image.bytes()[512..1536])
    );
}

#[test]
fn the_sector_number_advances_past_each_transfer() {
    let program = Program::start()
        .unlock()
        .command(b'i', 0, 1)
        .command(b'I', 0, 0)
        .command(b's', 0x1ffe_0000, 1)
        .command(b's', 0x1ffe_0200, 1) // continues at sector 1
        .lw(12, 0x204, T1)
        .lw(13, 4, T0)
        .lw(14, 8, T0);
    let mut machine = machine(&program, Some(card()));
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 12) >> 24, 1);
    // cfg.c replies with the address `cfg_translate_address` rewrote: the
    // buffer's internal address 0x05000000 plus the offset.
    assert_eq!(register(&machine, 13), 0x0500_0200);
    assert_eq!(register(&machine, 14), 1);
}

#[test]
fn guest_sector_writes_stay_in_the_machine_and_survive_a_snapshot() {
    let program = Program::start()
        .unlock()
        .command(b'i', 0, 1)
        .store(u32::from_be_bytes(*b"NEW!"), 0x200, T1)
        .command(b'I', 2, 0)
        .command(b'S', 0x1ffe_0000, 2) // sector 2 from the buffer start
        .command(b'I', 2, 0)
        .command(b's', 0x1ffe_1000, 2) // read both back
        .lw(12, 0x1200, T1);
    let image = card();
    let mut machine = machine(&program, Some(image.clone()));
    let half = program.len() / 2;
    assert_eq!(run(&mut machine, 3 + half), ExecutionExit::BudgetExhausted);
    let snapshot = machine.snapshot();
    let digest = machine.state_digest();
    assert_eq!(
        run(&mut machine, program.len() - half),
        ExecutionExit::BudgetExhausted
    );
    let finished = machine.state_digest();
    assert_eq!(register(&machine, 12), u32::from_be_bytes(*b"NEW!"));
    let written: Vec<u32> = machine
        .sd_card_written_sectors()
        .map(|(sector, _)| sector)
        .collect();
    // Sector 2 now holds zeros from the buffer; sector 3 the NEW! word.
    assert_eq!(written, [2, 3]);
    let (_, sector3) = machine.sd_card_written_sectors().nth(1).unwrap();
    assert_eq!(&sector3[..4], b"NEW!");
    assert_eq!(machine.sd_card_image().unwrap().bytes(), image.bytes());

    machine.restore(&snapshot);
    assert_eq!(machine.state_digest(), digest);
    assert_eq!(
        run(&mut machine, program.len() - half),
        ExecutionExit::BudgetExhausted
    );
    assert_eq!(machine.state_digest(), finished);

    // An encoded snapshot needs the same card.
    let bytes = machine.snapshot().to_bytes();
    let other = SdCardImage::new(Arc::from(vec![0xff; 4 * 512])).unwrap();
    let mismatched = self::machine(&program, Some(other));
    assert!(pinch64_core::Snapshot::from_bytes(&bytes, &mismatched).is_err());
    assert!(pinch64_core::Snapshot::from_bytes(&bytes, &bare_machine(&program)).is_err());
    // A decoded snapshot takes the card image from the decoding machine.
    let encoded = {
        let mut machine = self::machine(&program, Some(image.clone()));
        assert_eq!(run(&mut machine, 3 + half), ExecutionExit::BudgetExhausted);
        machine.snapshot().to_bytes()
    };
    let mut matching = self::machine(&program, Some(image));
    let decoded = pinch64_core::Snapshot::from_bytes(&encoded, &matching).unwrap();
    matching.restore(&decoded);
    assert_eq!(matching.state_digest(), digest);
    assert_eq!(
        run(&mut matching, program.len() - half),
        ExecutionExit::BudgetExhausted
    );
    assert_eq!(matching.state_digest(), finished);
    assert_eq!(register(&matching, 12), u32::from_be_bytes(*b"NEW!"));
}

#[test]
fn card_commands_report_firmware_error_codes() {
    let program = Program::start()
        .unlock()
        .command(b's', 0x1ffe_0000, 1) // before init: the SD lock is free
        .lw(12, 4, T0)
        .command(b'i', 0, 1) // init without a card
        .lw(13, 4, T0)
        .command(b'i', 0, 9) // no such operation
        .lw(14, 4, T0)
        .command(b's', 0x1000_0000, 0) // zero sectors: invalid address
        .lw(15, 4, T0)
        .command(b's', 0x1ffe_0000, 0x80_0000) // too many sectors
        .lw(16, 4, T0)
        .command(b's', 0x0400_0000, 1) // unmapped address
        .lw(17, 4, T0);
    let mut machine = machine(&program, None);
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 12), 0x0200_001e);
    assert_eq!(register(&machine, 13), 0x0200_0001);
    assert_eq!(register(&machine, 14), 0x0200_0005);
    assert_eq!(register(&machine, 15), 0x0200_0004);
    assert_eq!(register(&machine, 16), 0x0200_0003);
    assert_eq!(register(&machine, 17), 0x0200_0004);
}

#[test]
fn deinit_releases_the_card_until_the_next_init() {
    let program = Program::start()
        .unlock()
        .command(b'i', 0, 1)
        .command(b'i', 0, 0) // SD_OP_DEINIT
        .command(b'i', 0, 2)
        .lw(12, 8, T0)
        .command(b'I', 0, 0)
        .lw(13, 4, T0)
        .command(b'i', 0, 4) // byte swap needs the lock
        .lw(14, 4, T0);
    let mut machine = machine(&program, Some(card()));
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 12), 1); // inserted only
    assert_eq!(register(&machine, 13), 0x0200_001e);
    assert_eq!(register(&machine, 14), 0x0200_001e);
}

/// Run `program` and expect it to stop at its last store without effects.
fn assert_stops_at_last_store(program: Program, card: Option<SdCardImage>, address: u64) {
    assert_stops_at_last(program, card, address, Access::Store);
}

/// Run `program` and expect it to stop at its last access without effects.
fn assert_stops_at_last(program: Program, card: Option<SdCardImage>, address: u64, access: Access) {
    let mut machine = machine(&program, card);
    let stop = ExecutionExit::UnsupportedAddress {
        address: VirtualAddress(address),
        access,
    };
    assert_eq!(run(&mut machine, 100_000), stop);
    let last = 0xffff_ffff_a000_0000 + 4 * (program.len() - 1);
    assert_eq!(machine.observe_cpu().pc, VirtualAddress(last));
    // Nothing changed: trying again stops the same way.
    let before = machine.state_digest();
    let report = machine.run(RunRequest {
        stop_at: None,
        instruction_budget: 1,
        event_at: None,
    });
    assert_eq!(report.exit, stop);
    assert_eq!(report.retired, 0);
    assert_eq!(machine.state_digest(), before);
}

#[test]
fn work_outside_the_modeled_subset_stops_at_the_store() {
    let scr = 0xffff_ffff_bfff_0000;
    // A sector past the end of the card.
    let past_end = Program::start()
        .unlock()
        .command(b'i', 0, 1)
        .command(b'I', 3, 0)
        .store(0x1ffe_0000, 4, T0)
        .store(2, 8, T0)
        .li(T2, u32::from(b's'))
        .sw(T2, 0, T0);
    assert_stops_at_last_store(past_end, Some(card()), scr);

    // Reading sectors into SDRAM.
    let sdram = Program::start()
        .unlock()
        .command(b'i', 0, 1)
        .store(0x1000_0000, 4, T0)
        .store(1, 8, T0)
        .li(T2, u32::from(b's'))
        .sw(T2, 0, T0);
    assert_stops_at_last_store(sdram, Some(card()), scr);

    // A length that passes the firmware's 32-bit range check only by
    // wrapping: 0x1FFE0000 + 0x700100 * 512 wraps to 0. The firmware then
    // goes on to the transfer.
    let wrapped = Program::start()
        .unlock()
        .command(b'i', 0, 1)
        .store(0x1ffe_0000, 4, T0)
        .store(0x0070_0100, 8, T0)
        .li(T2, u32::from(b's'))
        .sw(T2, 0, T0);
    assert_stops_at_last_store(wrapped, Some(card()), scr);

    // A command-finished interrupt request.
    let interrupt = Program::start()
        .unlock()
        .li(T2, 0x100 | u32::from(b'v'))
        .sw(T2, 0, T0);
    assert_stops_at_last_store(interrupt, None, scr);

    // USB_READ, which waits for data the host never sends.
    let usb = Program::start()
        .unlock()
        .store(0x1ffe_0000, 4, T0)
        .store(4, 8, T0)
        .li(T2, u32::from(b'm'))
        .sw(T2, 0, T0);
    assert_stops_at_last_store(usb, None, scr);

    // A store to ROM while ROM writes are enabled.
    let rom = Program::start()
        .unlock()
        .command(b'C', 1, 1)
        .lui(T2, 0xb000)
        .sw(0, 0x2000, T2);
    assert_stops_at_last_store(rom, None, 0xffff_ffff_b000_2000);
}

#[test]
fn a_locked_board_leaves_its_windows_unpopulated() {
    // Without the unlock sequence, the buffer window ignores stores and
    // reads like other unpopulated Domain 1 space.
    let program = Program::start()
        .store(0x1234_5678, 0, T1)
        .lw(12, 0, T1)
        .lw(13, 0x04, T0);
    let mut machine = machine(&program, None);
    run_program(&mut machine, &program);
    assert_eq!(register(&machine, 12), 0);
    assert_eq!(register(&machine, 13), 0x0004_0004);
}

#[test]
fn the_board_is_a_cold_launch_choice_for_a_cartridge() {
    let program = Program::start();
    let mut machine = machine(&program, None);
    run(&mut machine, 1);
    assert_eq!(machine.attach_sc64(None), Err(Sc64AttachError::NotCold));

    let mut machine = Machine::new(VirtualAddress(0xffff_ffff_a000_0000));
    assert_eq!(machine.attach_sc64(None), Err(Sc64AttachError::NoCartridge));
}

#[test]
fn saved_card_writes_resume_in_a_new_session_under_the_same_card() {
    let write = Program::start()
        .unlock()
        .command(b'i', 0, 1)
        .store(u32::from_be_bytes(*b"NEW!"), 0x200, T1)
        .command(b'I', 2, 0)
        .command(b'S', 0x1ffe_0000, 2);
    let image = card();
    let mut first = machine(&write, Some(image.clone()));
    let before = first.snapshot();
    assert!(before.matches_sd_card_writes(&first));
    run_program(&mut first, &write);
    // Save protection can tell a state from before the writes.
    assert!(!before.matches_sd_card_writes(&first));
    assert!(first.snapshot().matches_sd_card_writes(&first));
    let writes = first.sd_card_writes().unwrap();
    assert_eq!(writes.len(), 2);
    let file = writes.to_file(&image);
    assert_eq!(SdCardWrites::from_file(&image, &file), Ok(writes.clone()));

    // A later session reads sector 3 back from the resumed card.
    let read = Program::start()
        .unlock()
        .command(b'i', 0, 1)
        .command(b'I', 3, 0)
        .command(b's', 0x1ffe_0000, 1)
        .lw(12, 0, T1);
    let mut second = machine(&read, Some(image.clone()));
    let snapshot = second.snapshot();
    assert!(second.set_sd_card_writes(writes.clone()));
    assert_eq!(second.sd_card_writes(), Some(writes.clone()));
    // The card keeps its identity, so a state from either session matches.
    assert!(snapshot.matches_sd_card(&second));
    run_program(&mut second, &read);
    assert_eq!(register(&second, 12), u32::from_be_bytes(*b"NEW!"));
    // Only a cold machine with a card takes writes.
    assert!(!second.set_sd_card_writes(SdCardWrites::default()));
    let mut empty_slot = machine(&read, None);
    assert!(!empty_slot.set_sd_card_writes(writes.clone()));
    assert_eq!(empty_slot.sd_card_writes(), None);
    // A missing board counts as no writes; board mismatches are
    // matches_sd_card's to report.
    assert!(
        bare_machine(&read)
            .snapshot()
            .matches_sd_card_writes(&empty_slot)
    );
    assert!(!bare_machine(&read).snapshot().matches_sd_card(&empty_slot));
    assert!(writes.matches(&second) && !writes.matches(&empty_slot));
    assert_eq!(
        SdCardWrites::max_file_bytes(&image),
        44 + 4 * (4 + 512),
        "the header and four numbered sectors"
    );
}

#[test]
fn card_writes_files_are_refused_unless_they_fit_their_card() {
    let image = card();
    let mut sector = vec![0; 512];
    sector[0] = 1;
    let file = |count: u32, entries: &[(u32, &[u8])]| {
        let mut bytes = b"P64SDW\x00\x01".to_vec();
        bytes.extend(image.sha256());
        bytes.extend(count.to_be_bytes());
        for (number, data) in entries {
            bytes.extend(number.to_be_bytes());
            bytes.extend(*data);
        }
        bytes
    };
    let good = file(1, &[(3, &sector)]);
    let writes = SdCardWrites::from_file(&image, &good).unwrap();
    assert_eq!(writes.to_file(&image), good);
    for bad in [
        file(1, &[(4, &sector)]),               // past the card
        file(2, &[(1, &sector), (1, &sector)]), // a sector twice
        file(1, &[(1, &sector[..511])]),        // cut short
        file(0, &[(1, &sector)]),               // trailing bytes
        file(5, &[]),                           // more sectors than the card
        good[1..].to_vec(),                     // no magic
    ] {
        assert_eq!(
            SdCardWrites::from_file(&image, &bad),
            Err(SdCardWritesError::Format)
        );
    }
    let other = SdCardImage::new(vec![0; 512].into()).unwrap();
    assert_eq!(
        SdCardWrites::from_file(&other, &good),
        Err(SdCardWritesError::OtherCard)
    );
    // A writes file outside the card's sectors does not resume.
    let mut machine = machine(&Program::start(), Some(other));
    assert!(!machine.set_sd_card_writes(writes));
}

#[test]
fn card_images_are_whole_sectors() {
    assert_eq!(
        SdCardImage::new(Arc::from(Vec::new())).err(),
        Some(SdCardImageError::Empty)
    );
    assert_eq!(
        SdCardImage::new(Arc::from(vec![0; 513])).err(),
        Some(SdCardImageError::PartialSector)
    );
    assert_eq!(card().sectors(), 4);
}

#[test]
fn rdram_reaches_a_sector_through_pi_dma_to_the_buffer() {
    let program = Program::start()
        .unlock()
        .command(b'i', 0, 1)
        .li(T2, 0) // source: the program itself at RDRAM 0
        .sw(T2, 0x00, PI)
        .li(T2, 0x1ffe_0000)
        .sw(T2, 0x04, PI)
        .li(T2, 512 - 1)
        .sw(T2, 0x08, PI) // PI_RD_LEN: RDRAM to the buffer
        .wait_for_pi()
        .command(b'I', 1, 0)
        .command(b'S', 0x1ffe_0000, 1);
    let mut machine = machine(&program, Some(card()));
    assert_eq!(run(&mut machine, 20_000), ExecutionExit::BudgetExhausted);
    let source = machine
        .observe_bytes(PhysicalAddress(0), 512)
        .unwrap()
        .to_vec();
    let written: Vec<_> = machine.sd_card_written_sectors().collect();
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].0, 1);
    assert_eq!(&written[0].1[..], &source[..]);
}

#[test]
fn a_dma_past_the_data_buffer_stops_at_the_length_store() {
    let program = Program::start()
        .unlock()
        .li(T2, DESTINATION)
        .sw(T2, 0x00, PI)
        .li(T2, 0x1ffe_1f00)
        .sw(T2, 0x04, PI)
        .li(T2, 0x200 - 1)
        .sw(T2, 0x0c, PI);
    assert_stops_at_last_store(program, None, 0xffff_ffff_a460_000c);
}

/// Program a PI DMA of `length` bytes between RDRAM and `cart`, ending with
/// the length store at `register` (0x08 reads RDRAM, 0x0c writes it).
fn dma(program: Program, cart: u32, length: u32, register: u16) -> Program {
    program
        .li(T2, DESTINATION)
        .sw(T2, 0x00, PI)
        .li(T2, cart)
        .sw(T2, 0x04, PI)
        .li(T2, length - 1)
        .sw(T2, register, PI)
}

#[test]
fn open_bus_dma_stops_where_the_board_decodes() {
    let pi_rd_len = 0xffff_ffff_a460_0008;
    let pi_wr_len = 0xffff_ffff_a460_000c;
    // The register file hears writes even when locked.
    assert_stops_at_last_store(
        dma(Program::start(), 0x1ffe_ff00, 0x200, 0x08),
        None,
        pi_rd_len,
    );
    assert_stops_at_last_store(
        dma(Program::start(), 0x1fff_0000, 0x20, 0x08),
        None,
        pi_rd_len,
    );
    // Unlocked, the ROM shadow below the buffer is decoded too.
    assert_stops_at_last_store(
        dma(Program::start().unlock(), 0x1ffb_ff00, 0x200, 0x0c),
        None,
        pi_wr_len,
    );

    // Below the decoded windows the open-bus transfers still run.
    for program in [
        dma(Program::start(), 0x1ffe_fe00, 0x200, 0x08).wait_for_pi(),
        dma(Program::start().unlock(), 0x1ffb_fe00, 0x200, 0x0c).wait_for_pi(),
    ] {
        let mut machine = machine(&program, None);
        assert_eq!(run(&mut machine, 20_000), ExecutionExit::BudgetExhausted);
    }
}

#[test]
fn an_in_memory_snapshot_brings_its_board_to_a_machine_without_one() {
    let program = Program::start()
        .unlock()
        .command(b'i', 0, 1)
        .store(u32::from_be_bytes(*b"NEW!"), 0, T1)
        .command(b'I', 1, 0)
        .command(b'S', 0x1ffe_0000, 1)
        .lw(12, 4, T0);
    let mut with_board = machine(&program, Some(card()));
    // Stop just after a register store, while its PI write is pending.
    let mid = 3 + program.len() - 4;
    assert_eq!(run(&mut with_board, mid), ExecutionExit::BudgetExhausted);
    let snapshot = with_board.snapshot();
    assert_eq!(run(&mut with_board, 20_000), ExecutionExit::BudgetExhausted);

    let mut without = bare_machine(&program);
    without.restore(&snapshot);
    assert_eq!(run(&mut without, 20_000), ExecutionExit::BudgetExhausted);
    assert_eq!(without.state_digest(), with_board.state_digest());
    assert_eq!(register(&without, 12), 0x0500_0000);
    let written: Vec<_> = without.sd_card_written_sectors().collect();
    assert_eq!(written.len(), 1);
    assert_eq!(&written[0].1[..4], b"NEW!");
}

#[test]
fn a_carried_board_starts_again_with_the_card_contents() {
    let program = Program::start()
        .unlock()
        .command(b'i', 0, 1)
        .store(u32::from_be_bytes(*b"KEEP"), 0, T1)
        .command(b'I', 1, 0)
        .command(b'S', 0x1ffe_0000, 1);
    let mut first = machine(&program, Some(card()));
    run_program(&mut first, &program);
    let written: Vec<_> = first
        .sd_card_written_sectors()
        .map(|(s, b)| (s, *b))
        .collect();
    assert_eq!(written.len(), 1);

    // The next power cycle: a locked board whose card needs init again.
    let after = Program::start()
        .lw(12, 0x0c, T0) // locked: open bus
        .unlock()
        .command(b'I', 1, 0)
        .command(b's', 0x1ffe_0000, 1)
        .lw(13, 4, T0) // the SD lock is free again
        .command(b'i', 0, 1)
        .command(b'I', 1, 0)
        .command(b's', 0x1ffe_0000, 1)
        .lw(14, 0, T1);
    let mut second = bare_machine(&after);
    assert_eq!(second.carry_sc64_from(&first), Ok(true));
    let carried: Vec<_> = second
        .sd_card_written_sectors()
        .map(|(s, b)| (s, *b))
        .collect();
    assert_eq!(carried, written);
    run_program(&mut second, &after);
    assert_eq!(register(&second, 12), 0x000c_000c);
    assert_eq!(register(&second, 13), 0x0200_001e); // SD error, LOCKED
    assert_eq!(register(&second, 14), u32::from_be_bytes(*b"KEEP"));

    // An empty slot stays empty, and no board carries nothing.
    let empty = machine(&after, None);
    let mut next = bare_machine(&after);
    assert_eq!(next.carry_sc64_from(&empty), Ok(true));
    assert!(next.sd_card_image().is_none());
    assert_eq!(
        next.attach_sc64(None),
        Err(Sc64AttachError::AlreadyAttached)
    );
    let boardless = bare_machine(&after);
    let mut target = bare_machine(&after);
    assert_eq!(target.carry_sc64_from(&boardless), Ok(false));
    assert!(target.attach_sc64(None).is_ok());
}

/// The libdragon `usb_sc64_write` debug area: the last 8 MiB of SDRAM.
const DEBUG_AREA: u32 = 0x1380_0000;

/// Copy the first `length` bytes of RDRAM, the program itself, to SDRAM at
/// `cart` with ROM writes enabled, as libdragon's `usb_sc64_write` does.
fn write_sdram(program: Program, cart: u32, length: u32) -> Program {
    program
        .command(b'C', 1, 1)
        .li(T2, 0)
        .sw(T2, 0x00, PI)
        .li(T2, cart)
        .sw(T2, 0x04, PI)
        .li(T2, length - 1)
        .sw(T2, 0x08, PI)
        .wait_for_pi()
        .command(b'C', 1, 0)
}

fn program_bytes(machine: &Machine, length: usize) -> Vec<u8> {
    machine
        .observe_bytes(PhysicalAddress(0), length)
        .unwrap()
        .to_vec()
}

fn usb_program() -> Program {
    let program = Program::start()
        .unlock()
        .command(b'U', 0, 0x55)
        .lw(12, 4, T0) // never busy
        .lw(13, 8, T0) // DATA1 stays
        .command(b'u', 0, 0)
        .lw(14, 4, T0) // nothing to read
        .lw(15, 8, T0)
        .store(u32::from_be_bytes(*b"HI!\n"), 0x100, T1)
        .command(b'M', 0x1ffe_0100, 0x0100_0004)
        .lw(16, 4, T0); // the translated address
    write_sdram(program, DEBUG_AREA, 16)
        .command(b'M', 0x1000_0000 | DEBUG_AREA, 0x0500_0010)
        .lw(17, 4, T0)
        .lw(18, 0, T0)
}

#[test]
fn usb_writes_reach_the_host_from_the_buffer_and_written_sdram() {
    let program = usb_program();
    let mut machine = machine(&program, None);
    assert_eq!(run(&mut machine, 20_000), ExecutionExit::BudgetExhausted);
    assert_eq!(register(&machine, 12), 0);
    assert_eq!(register(&machine, 13), 0x55);
    assert_eq!(register(&machine, 14), 0);
    assert_eq!(register(&machine, 15), 0);
    assert_eq!(register(&machine, 16), 0x0500_0100);
    assert_eq!(register(&machine, 17), DEBUG_AREA - 0x1000_0000);
    // No error, the command still names USB_WRITE.
    assert_eq!(register(&machine, 18) & 0x4000_ffff, u32::from(b'M'));
    let output = machine.take_sc64_usb_output();
    assert_eq!(output.dropped, 0);
    assert_eq!(
        output.packets,
        [
            Sc64UsbPacket {
                datatype: 1,
                bytes: b"HI!\n".to_vec(),
            },
            Sc64UsbPacket {
                datatype: 5,
                bytes: program_bytes(&machine, 16),
            },
        ]
    );
    assert_eq!(machine.take_sc64_usb_output(), Default::default());
    // Without a board there is nothing to drain.
    assert_eq!(
        bare_machine(&program).take_sc64_usb_output(),
        Default::default()
    );
}

#[test]
fn usb_writes_report_firmware_address_errors() {
    let program = Program::start()
        .unlock()
        .command(b'M', 0x1ffe_0000, 0x0100_0000) // empty packet
        .lw(12, 4, T0)
        .command(b'M', 0x0400_0000, 0x0100_0004) // unmapped
        .lw(13, 4, T0)
        .command(b'M', 0x1ffe_1ffc, 0x0100_0008) // past the buffer
        .lw(14, 4, T0)
        .command(b'M', 0x1ffc_0000, 0x0100_0004) // flash: not a USB source
        .lw(16, 4, T0)
        .command(b'M', 0x1400_0000, 0x0100_0004)
        .lw(17, 4, T0)
        .lw(15, 0, T0);
    let mut machine = machine(&program, None);
    run_program(&mut machine, &program);
    // CFG_ERROR_INVALID_ADDRESS
    assert_eq!(register(&machine, 12), 0x0100_0003);
    assert_eq!(register(&machine, 13), 0x0100_0003);
    assert_eq!(register(&machine, 14), 0x0100_0003);
    assert_eq!(register(&machine, 16), 0x0100_0003);
    assert_eq!(register(&machine, 17), 0x0100_0003);
    assert_eq!(register(&machine, 15) & 0x4000_0000, 0x4000_0000);
    assert!(machine.take_sc64_usb_output().packets.is_empty());
}

#[test]
fn sdram_outside_the_model_stops_before_any_effect() {
    let scr = 0xffff_ffff_bfff_0000;
    let pi_rd_len = 0xffff_ffff_a460_0008;
    let pi_wr_len = 0xffff_ffff_a460_000c;
    // SDRAM the guest never wrote, and SDRAM holding the cartridge image.
    for address in [0x1000_0000 | DEBUG_AREA, 0x1000_0000] {
        let program = Program::start()
            .unlock()
            .store(address, 4, T0)
            .store(0x0100_0004, 8, T0)
            .li(T2, u32::from(b'M'))
            .sw(T2, 0, T0);
        assert_stops_at_last_store(program, None, scr);
    }
    // A packet from an odd buffer address.
    let odd = Program::start()
        .unlock()
        .store(0x1ffe_0001, 4, T0)
        .store(0x0100_0004, 8, T0)
        .li(T2, u32::from(b'M'))
        .sw(T2, 0, T0);
    assert_stops_at_last_store(odd, None, scr);
    // A packet that runs past what the guest wrote.
    let partly = write_sdram(Program::start().unlock(), DEBUG_AREA, 16)
        .store(DEBUG_AREA, 4, T0)
        .store(0x0100_0012, 8, T0)
        .li(T2, u32::from(b'M'))
        .sw(T2, 0, T0);
    assert_stops_at_last_store(partly, None, scr);
    // Writing over the cartridge image.
    assert_stops_at_last_store(
        dma(
            Program::start().unlock().command(b'C', 1, 1),
            0x1000_0000,
            16,
            0x08,
        ),
        None,
        pi_rd_len,
    );
    // Writing SDRAM with ROM writes disabled.
    assert_stops_at_last_store(
        dma(Program::start().unlock(), DEBUG_AREA, 16, 0x08),
        None,
        pi_rd_len,
    );
    // Reading written SDRAM back by DMA or by a load.
    assert_stops_at_last_store(
        dma(
            write_sdram(Program::start().unlock(), DEBUG_AREA, 16),
            DEBUG_AREA + 8,
            16,
            0x0c,
        ),
        None,
        pi_wr_len,
    );
    let load = write_sdram(Program::start().unlock(), DEBUG_AREA, 16)
        .lui(T2, 0xb380)
        .lw(12, 12, T2);
    assert_stops_at_last(load, None, 0xffff_ffff_b380_000c, Access::Load);
    // Bytes beside the written ones still read as before.
    let beside = write_sdram(Program::start().unlock(), DEBUG_AREA, 16)
        .lui(T2, 0xb380)
        .lw(12, 16, T2);
    let mut machine = machine(&beside, None);
    assert_eq!(run(&mut machine, 20_000), ExecutionExit::BudgetExhausted);
    // The open-bus word: the low address halfword twice.
    assert_eq!(register(&machine, 12), 0x0010_0010);
}

#[test]
fn written_sdram_survives_snapshots_but_sent_packets_stay_with_the_host() {
    let program = usb_program();
    let mut machine = machine(&program, None);
    // Run until the SDRAM copy finished, before the second USB_WRITE.
    let mut snapshot = None;
    for _ in 0..20_000 {
        assert_eq!(run(&mut machine, 1), ExecutionExit::BudgetExhausted);
        let output = machine.take_sc64_usb_output();
        if !output.packets.is_empty() {
            assert_eq!(output.packets.len(), 1);
            snapshot = Some(machine.snapshot());
            break;
        }
    }
    let snapshot = snapshot.expect("the buffer packet was sent");
    let digest = machine.state_digest();
    assert_eq!(run(&mut machine, 20_000), ExecutionExit::BudgetExhausted);
    let finished = machine.state_digest();
    let sent = machine.take_sc64_usb_output();
    assert_eq!(sent.packets.len(), 1);

    // An undrained packet stays through a restore.
    machine.restore(&snapshot);
    assert_eq!(machine.state_digest(), digest);
    assert_eq!(run(&mut machine, 20_000), ExecutionExit::BudgetExhausted);
    let undrained = machine.take_sc64_usb_output();
    assert_eq!(machine.state_digest(), finished);
    assert_eq!(undrained, sent);
    // A snapshot carries no host output.
    machine.restore(&snapshot);
    assert_eq!(run(&mut machine, 20_000), ExecutionExit::BudgetExhausted);
    let with_packet = machine.snapshot();
    assert_eq!(machine.take_sc64_usb_output(), sent);
    machine.restore(&with_packet);
    assert_eq!(machine.take_sc64_usb_output(), Default::default());

    // An encoded snapshot carries the written SDRAM.
    let mut decoded_machine = self::machine(&program, None);
    let decoded =
        pinch64_core::Snapshot::from_bytes(&snapshot.to_bytes(), &decoded_machine).unwrap();
    decoded_machine.restore(&decoded);
    assert_eq!(decoded_machine.state_digest(), digest);
    assert_eq!(
        run(&mut decoded_machine, 20_000),
        ExecutionExit::BudgetExhausted
    );
    assert_eq!(decoded_machine.state_digest(), finished);
    assert_eq!(decoded_machine.take_sc64_usb_output(), sent);
}

#[test]
fn a_carried_board_keeps_undrained_packets_but_not_sdram() {
    let program = usb_program();
    let mut first = machine(&program, None);
    assert_eq!(run(&mut first, 20_000), ExecutionExit::BudgetExhausted);

    // After the power cycle the SDRAM copy is gone.
    let after = Program::start()
        .unlock()
        .store(0x1000_0000 | DEBUG_AREA, 4, T0)
        .store(0x0100_0004, 8, T0)
        .li(T2, u32::from(b'M'))
        .sw(T2, 0, T0);
    let mut second = bare_machine(&after);
    assert_eq!(second.carry_sc64_from(&first), Ok(true));
    let sent = first.take_sc64_usb_output();
    assert_eq!(sent.packets.len(), 2);
    let stores = after.len() - 1;
    assert_eq!(run(&mut second, 3 + stores), ExecutionExit::BudgetExhausted);
    assert!(matches!(
        run(&mut second, 1),
        ExecutionExit::UnsupportedAddress { .. }
    ));
    assert_eq!(second.take_sc64_usb_output(), sent);
}
