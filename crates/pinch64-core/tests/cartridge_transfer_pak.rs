// SPDX-License-Identifier: GPL-3.0-or-later

//! The Transfer Pak in the Pak slot of controllers 2–4.
//!
//! Expected bytes come from libdragon (`src/joybus/tpak.c`, `include/tpak.h`
//! and `src/joybus/joypad_accessory.c`, trunk 2026, public domain) and Pan
//! Docs for the Game Boy side, not from the core's Pak model:
//!
//! - libdragon detects a Transfer Pak by writing 0x84 to 0x8000 and reading
//!   0x84 back, after a Rumble Pak probe (0x80) that reads back otherwise.
//! - `tpak_init` writes 0x84 to 0x8000 and 1 to 0xB000, then requires
//!   status bit 0 (ready) and no bit 6 (cartridge removed). Bit 7 reports
//!   power and bits 2–3 the reset state.
//! - Bank `n` at 0xA000 maps Game Boy addresses `n * 0x4000` onward at
//!   0xC000–0xFFFF; cartridge RAM (A000–BFFF) is in bank 2 at 0xE000.
//! - The reset-state step from 3 to 2 after access mode turns on is ares's
//!   and Mupen64Plus's. Its decay after access mode turns off (2, 1, 0),
//!   access-mode gating and the cartridge reset on access entry are ares's
//!   alone. Stepping once per read packet with every status byte equal is
//!   Pinch64's own choice (ares steps per byte; libdragon reads byte 0);
//!   the test that depends on it says so.

use std::sync::Arc;

use pinch64_core::{
    Accessory, CartridgeImage, ControllerState, ExecutionExit, GUEST_TICKS_PER_SECOND,
    GameBoyCartridge, GameBoyClock, GameBoyMapper, GuestTime, Machine, PhysicalAddress, RunReport,
    RunRequest, VirtualAddress,
};

const PORT_1: usize = 0;
const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const FRAME: u32 = 0x200;
const REPLY: u32 = 0x280;

const TRANSFER: [u32; 13] = [
    0x3c08_a480, // lui t0, $a480, SI
    0x3409_0200, // ori t1, zero, $200, request
    0xad09_0000, // sw t1, SI_DRAM_ADDR
    0x3c0a_1fc0, // lui t2, $1fc0
    0x354a_07c0, // ori t2, t2, $7c0
    0xad0a_0010, // sw t2, WR64B
    0,
    0xad00_0018, // acknowledge the completed WR64B
    0x3409_0280, // ori t1, zero, $280, response
    0xad09_0000, // sw t1, SI_DRAM_ADDR
    0xad0a_0004, // sw t2, RD64B
    0,           // let the reply commit
    0xad00_0018, // acknowledge the completed RD64B
];

fn machine(transfers: usize) -> Machine {
    let mut rom = vec![0; 0x1000 + transfers * TRANSFER.len() * 4];
    rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (bytes, word) in rom[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(TRANSFER.repeat(transfers))
    {
        *bytes = word.to_be_bytes();
    }
    let image = CartridgeImage::from_bytes(rom).unwrap();
    Machine::load_cartridge_test_program(image, ENTRY).unwrap()
}

/// Run one frame through WR64B and RD64B and return PIF RAM as read back.
fn transfer(machine: &mut Machine, frame: [u8; 64]) -> [u8; 64] {
    for (offset, byte) in frame.into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(FRAME + offset as u32), byte)
            .unwrap();
    }
    let retired = TRANSFER.len() as u64;
    assert_eq!(
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: retired,
            event_at: None
        }),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired
        }
    );
    machine
        .observe_bytes(PhysicalAddress(REPLY), 64)
        .unwrap()
        .try_into()
        .unwrap()
}

/// Run one packet on `port` (0 for port 1), the channels before it skipped
/// with zero bytes as libdragon addresses a single port, and return its RX
/// length byte and reply.
fn exchange(
    machine: &mut Machine,
    port: usize,
    packet: &[u8],
    reply_bytes: usize,
) -> (u8, Vec<u8>) {
    let mut frame = [0; 64];
    let at = port + packet.len();
    frame[port..at].copy_from_slice(packet);
    frame[at..at + reply_bytes].fill(0xff);
    frame[at + reply_bytes] = 0xfe;
    frame[63] = 1;
    let reply = transfer(machine, frame);
    (reply[port + 1], reply[at..at + reply_bytes].to_vec())
}

// libdragon `joybus_accessory_calculate_addr_checksum`.
fn checksummed(address: u16) -> u16 {
    const XOR: [u16; 16] = [
        0x00, 0x00, 0x00, 0x00, 0x00, 0x15, 0x1f, 0x0b, 0x16, 0x19, 0x07, 0x0e, 0x1c, 0x0d, 0x1a,
        0x01,
    ];
    let address = address & !0x1f;
    let checksum = (5..16)
        .filter(|bit| address >> bit & 1 != 0)
        .fold(0, |checksum, bit| checksum ^ XOR[bit]);
    address | checksum & 0x1f
}

// libdragon `joybus_accessory_calculate_data_crc`, which applies one XOR
// term per set bit of each byte.
fn data_crc(data: &[u8; 32]) -> u8 {
    const TERMS: [u8; 8] = [0x85, 0x8f, 0x9b, 0xb3, 0xe3, 0x43, 0x86, 0x89];
    data.iter().fold(0, |crc, byte| {
        let x = crc ^ byte;
        (0..8)
            .filter(|bit| x >> bit & 1 != 0)
            .fold(0, |crc, bit| crc ^ TERMS[bit])
    })
}

const PORT_2: usize = 1;

fn read_block(machine: &mut Machine, address: u16) -> [u8; 32] {
    read_port_block(machine, PORT_2, address)
}

fn read_port_block(machine: &mut Machine, port: usize, address: u16) -> [u8; 32] {
    let [high, low] = checksummed(address).to_be_bytes();
    let (flags, reply) = exchange(machine, port, &[3, 33, 2, high, low], 33);
    assert_eq!(flags, 33);
    let data: [u8; 32] = reply[..32].try_into().unwrap();
    assert_eq!(reply[32], data_crc(&data), "read CRC at {address:#06x}");
    data
}

fn write_block(machine: &mut Machine, address: u16, data: [u8; 32]) {
    write_port_block(machine, PORT_2, address, data);
}

fn write_port_block(machine: &mut Machine, port: usize, address: u16, data: [u8; 32]) {
    let mut packet = vec![35, 1, 3];
    packet.extend(checksummed(address).to_be_bytes());
    packet.extend(data);
    let (_, reply) = exchange(machine, port, &packet, 1);
    assert_eq!(reply, [data_crc(&data)], "write CRC at {address:#06x}");
}

fn set(machine: &mut Machine, address: u16, value: u8) {
    write_block(machine, address, [value; 32]);
}

/// Status byte 0, the one libdragon's `tpak_get_status` reads.
fn status(machine: &mut Machine) -> u8 {
    read_block(machine, 0xb000)[0]
}

/// An MBC1 cartridge with 128 KiB of ROM, whose bytes name their 16 KiB
/// bank, and 8 KiB of battery-backed RAM.
fn game_boy_rom() -> Arc<[u8]> {
    let mut rom: Vec<u8> = (0..8u8)
        .flat_map(|bank| std::iter::repeat_n(bank, 0x4000))
        .collect();
    rom[0x134..0x13f].copy_from_slice(b"PINCH64TEST");
    rom[0x147] = 0x03; // MBC1+RAM+BATTERY
    rom[0x148] = 0x02; // 128 KiB
    rom[0x149] = 0x02; // 8 KiB
    rom.into()
}

fn with_transfer_pak(transfers: usize, cartridge: Option<GameBoyCartridge>) -> Machine {
    let mut machine = machine(transfers);
    assert!(machine.set_extra_controller(PORT_2, Some(ControllerState::default())));
    assert!(machine.set_extra_pak(PORT_2, Some(Accessory::TransferPak(cartridge))));
    // Consume the insertion report, as libultra and libdragon do first.
    let (_, reply) = exchange(&mut machine, PORT_2, &[1, 3, 0], 3);
    assert_eq!(reply, [5, 0, 3]);
    machine
}

fn mounted() -> GameBoyCartridge {
    let save = vec![0xa5; 0x2000].into_boxed_slice();
    let cartridge = GameBoyCartridge::new(game_boy_rom(), Some(save)).unwrap();
    assert_eq!(cartridge.mapper(), GameBoyMapper::Mbc1);
    cartridge
}

#[test]
fn libdragon_detection_tells_a_transfer_pak_from_a_rumble_pak() {
    let mut machine = with_transfer_pak(8, Some(mounted()));
    set(&mut machine, 0x8000, 0xfe);
    // Rumble Pak probe: writes 0x80 and expects it back.
    set(&mut machine, 0x8000, 0x80);
    assert_ne!(read_block(&mut machine, 0x8000)[0], 0x80);
    // Transfer Pak probe: writes 0x84 and reads it back, then powers off.
    set(&mut machine, 0x8000, 0x84);
    assert_eq!(read_block(&mut machine, 0x8000), [0x84; 32]);
    set(&mut machine, 0x8000, 0xfe);
    assert_eq!(read_block(&mut machine, 0x8000), [0; 32]);
    assert_eq!(machine.extra_rumble_motor(PORT_2), None);
    assert_eq!(machine.extra_controller_pak(PORT_2), None);
}

#[test]
fn tpak_init_finds_a_ready_cartridge_and_the_reset_state_decays() {
    let mut machine = with_transfer_pak(12, Some(mounted()));
    assert_eq!(status(&mut machine), 0, "an unpowered Pak reads 0");
    set(&mut machine, 0x8000, 0x84);
    assert_eq!(status(&mut machine), 0x80, "powered, access mode off");
    set(&mut machine, 0xb000, 1);
    // Powered, reset state 3 then 2, ready.
    assert_eq!(status(&mut machine), 0x8d);
    assert_eq!(status(&mut machine), 0x89);
    assert_eq!(status(&mut machine), 0x89);
    set(&mut machine, 0xb000, 0);
    assert_eq!(status(&mut machine), 0x88);
    // Pinch64's choice: one step per read packet, the same in every byte.
    // ares would answer 0x80 here, having stepped through 1 within the
    // previous packet.
    assert_eq!(read_block(&mut machine, 0xb000), [0x84; 32]);
    assert_eq!(status(&mut machine), 0x80);
}

#[test]
fn an_empty_transfer_pak_reports_the_cartridge_removed() {
    let mut machine = with_transfer_pak(6, None);
    assert_eq!(machine.extra_transfer_pak(PORT_2), Some(None));
    set(&mut machine, 0x8000, 0x84);
    set(&mut machine, 0xb000, 1);
    let status = status(&mut machine);
    assert_ne!(status & 0x40, 0, "TPAK_STATUS_REMOVED");
    assert_eq!(status & 0x80, 0x80);
    assert_eq!(read_block(&mut machine, 0xc000), [0; 32]);
}

#[test]
fn the_cartridge_window_reads_rom_and_switches_mbc_banks() {
    let mut machine = with_transfer_pak(16, Some(mounted()));
    set(&mut machine, 0x8000, 0x84);
    set(&mut machine, 0xb000, 1);
    // Bank 0 maps Game Boy 0000–3FFF: the header's title and type bytes.
    set(&mut machine, 0xa000, 0);
    let header = read_block(&mut machine, 0xc120);
    assert_eq!(&header[0x14..0x1f], b"PINCH64TEST");
    let header = read_block(&mut machine, 0xc140);
    assert_eq!(header[7..10], [0x03, 0x02, 0x02]);
    // Bank 1 maps 4000–7FFF, the MBC's switchable bank, at power-on bank 1.
    set(&mut machine, 0xa000, 1);
    assert_eq!(read_block(&mut machine, 0xfe00), [1; 32]);
    // A write to Game Boy 2000 (Transfer Pak bank 0, 0xE000) selects bank 5.
    set(&mut machine, 0xa000, 0);
    set(&mut machine, 0xe000, 5);
    set(&mut machine, 0xa000, 1);
    assert_eq!(read_block(&mut machine, 0xc000), [5; 32]);
    // A bank above 3 selects bank 0 (not bank 1, as `5 & 3` would).
    set(&mut machine, 0xa000, 5);
    assert_eq!(read_block(&mut machine, 0xc000), [0; 32]);
}

#[test]
fn cartridge_ram_needs_the_mbc_enable_and_commits_to_the_save() {
    let mut machine = with_transfer_pak(12, Some(mounted()));
    set(&mut machine, 0x8000, 0x84);
    set(&mut machine, 0xb000, 1);
    set(&mut machine, 0xa000, 2);
    // Disabled RAM reads open bus and ignores writes.
    assert_eq!(read_block(&mut machine, 0xe000), [0xff; 32]);
    let data: [u8; 32] = std::array::from_fn(|index| index as u8 * 3);
    write_block(&mut machine, 0xe000, data);
    // Writing 0x0A to Game Boy 0000 enables it.
    set(&mut machine, 0xa000, 0);
    set(&mut machine, 0xc000, 0x0a);
    set(&mut machine, 0xa000, 2);
    assert_eq!(read_block(&mut machine, 0xe000), [0xa5; 32]);
    write_block(&mut machine, 0xe020, data);
    assert_eq!(read_block(&mut machine, 0xe020), data);
    let cartridge = machine.extra_transfer_pak(PORT_2).unwrap().unwrap();
    let save = cartridge.save().unwrap();
    assert_eq!(save[..0x20], [0xa5; 32]);
    assert_eq!(save[0x20..0x40], data);
}

#[test]
fn access_mode_off_hides_the_cartridge_and_re_entry_resets_the_mbc() {
    let mut machine = with_transfer_pak(20, Some(mounted()));
    set(&mut machine, 0x8000, 0x84);
    set(&mut machine, 0xb000, 1);
    set(&mut machine, 0xa000, 0);
    set(&mut machine, 0xe000, 6); // ROM bank 6
    set(&mut machine, 0xc000, 0x0a); // RAM enabled
    set(&mut machine, 0xa000, 1);
    assert_eq!(read_block(&mut machine, 0xc000), [6; 32]);
    set(&mut machine, 0xb000, 0);
    // Access mode off: reads 0 and ignores writes, here to the RAM.
    assert_eq!(read_block(&mut machine, 0xc000), [0; 32]);
    set(&mut machine, 0xa000, 2);
    set(&mut machine, 0xe000, 0x3c);
    let cartridge = machine.extra_transfer_pak(PORT_2).unwrap().unwrap();
    assert_eq!(cartridge.save().unwrap()[0], 0xa5);
    // Re-entry resets the MBC: ROM bank 1 and RAM disabled again.
    set(&mut machine, 0xb000, 1);
    assert_eq!(read_block(&mut machine, 0xe000), [0xff; 32]);
    set(&mut machine, 0xa000, 1);
    assert_eq!(read_block(&mut machine, 0xc000), [1; 32]);
}

#[test]
fn the_last_block_of_each_bank_ends_at_its_window_edge() {
    let mut machine = with_transfer_pak(12, Some(mounted()));
    set(&mut machine, 0x8000, 0x84);
    set(&mut machine, 0xb000, 1);
    set(&mut machine, 0xa000, 0);
    set(&mut machine, 0xc000, 0x0a);
    // Bank 2's last block is the end of cartridge RAM (Game Boy BFE0).
    set(&mut machine, 0xa000, 2);
    let data: [u8; 32] = std::array::from_fn(|index| 0x80 | index as u8);
    write_block(&mut machine, 0xffe0, data);
    assert_eq!(read_block(&mut machine, 0xffe0), data);
    let cartridge = machine.extra_transfer_pak(PORT_2).unwrap().unwrap();
    assert_eq!(cartridge.save().unwrap()[0x1fe0..], data);
    // Bank 3's last block ends at Game Boy FFFF, which no cartridge drives.
    set(&mut machine, 0xa000, 3);
    assert_eq!(read_block(&mut machine, 0xffe0), [0xff; 32]);
}

#[test]
fn an_unpowered_pak_ignores_everything_but_power() {
    let mut machine = with_transfer_pak(8, Some(mounted()));
    set(&mut machine, 0xa000, 1);
    set(&mut machine, 0xb000, 1);
    assert_eq!(read_block(&mut machine, 0xc000), [0; 32]);
    // Powering on selects bank 3 with access mode off.
    set(&mut machine, 0x8000, 0x84);
    assert_eq!(read_block(&mut machine, 0xa000), [3; 32]);
    assert_eq!(status(&mut machine), 0x80);
}

#[test]
fn replugging_the_controller_powers_the_pak_down_and_restores_exactly() {
    let mut machine = with_transfer_pak(12, Some(mounted()));
    set(&mut machine, 0x8000, 0x84);
    set(&mut machine, 0xb000, 1);
    let powered = machine.state_digest();
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    assert_eq!(replay.state_digest(), powered);
    assert_eq!(
        replay.extra_transfer_pak(PORT_2),
        machine.extra_transfer_pak(PORT_2)
    );

    assert!(machine.set_extra_controller(PORT_2, None));
    assert!(machine.set_extra_controller(PORT_2, Some(ControllerState::default())));
    assert_ne!(machine.state_digest(), powered);
    let (_, reply) = exchange(&mut machine, PORT_2, &[1, 3, 0], 3);
    assert_eq!(reply, [5, 0, 3], "the Pak reports insertion again");
    assert_eq!(status(&mut machine), 0, "and is unpowered");
    // The battery-backed RAM survives.
    let cartridge = machine.extra_transfer_pak(PORT_2).unwrap().unwrap();
    assert_eq!(cartridge.save().unwrap()[0], 0xa5);
}

#[test]
fn a_save_interrupted_between_blocks_keeps_the_blocks_already_written() {
    let mut machine = with_transfer_pak(24, Some(mounted()));
    let first: [u8; 32] = std::array::from_fn(|index| index as u8);
    let second = [0x3c; 32];
    let enable_ram = |machine: &mut Machine| {
        set(machine, 0x8000, 0x84);
        set(machine, 0xb000, 1);
        set(machine, 0xa000, 0);
        set(machine, 0xc000, 0x0a);
        set(machine, 0xa000, 2);
    };
    enable_ram(&mut machine);
    write_block(&mut machine, 0xe000, first);
    // The controller is pulled between two blocks of one save. Pinch64
    // applies a block within one Joybus exchange and changes plugs only
    // between exchanges. Following Mupen64Plus's plug_transferpak, the
    // replugged Pak is unpowered; ares keeps its state, and no hardware
    // capture settles it.
    assert!(machine.set_extra_controller(PORT_2, None));
    assert!(machine.set_extra_controller(PORT_2, Some(ControllerState::default())));
    let (_, reply) = exchange(&mut machine, PORT_2, &[1, 3, 0], 3);
    assert_eq!(reply, [5, 0, 3]);
    // Resuming without powering the Pak reaches nothing.
    write_block(&mut machine, 0xe020, second);
    let saved = |machine: &Machine| {
        let cartridge = machine.extra_transfer_pak(PORT_2).unwrap().unwrap();
        cartridge.save().unwrap()[..0x40].to_vec()
    };
    let mut expected = [first, [0xa5; 32]].concat();
    assert_eq!(saved(&machine), expected);
    // The cartridge is pulled too and put back with what it holds. The
    // new Pak starts unpowered, and entering access mode resets the
    // mapper, so RAM must be enabled again.
    let used = machine.extra_transfer_pak(PORT_2).unwrap().unwrap().clone();
    assert!(machine.set_extra_pak(PORT_2, Some(Accessory::TransferPak(None))));
    assert!(machine.set_extra_pak(PORT_2, Some(Accessory::TransferPak(Some(used)))));
    let (_, reply) = exchange(&mut machine, PORT_2, &[1, 3, 0], 3);
    assert_eq!(reply, [5, 0, 3], "the Pak reports insertion");
    write_block(&mut machine, 0xe020, second);
    assert_eq!(saved(&machine), expected, "the new Pak is unpowered");
    set(&mut machine, 0x8000, 0x84);
    set(&mut machine, 0xb000, 1);
    set(&mut machine, 0xa000, 2);
    write_block(&mut machine, 0xe020, second);
    assert_eq!(
        saved(&machine),
        expected,
        "RAM is disabled after access mode"
    );
    enable_ram(&mut machine);
    write_block(&mut machine, 0xe020, second);
    expected[0x20..].copy_from_slice(&second);
    assert_eq!(saved(&machine), expected);
}

#[test]
fn transfer_pak_media_changes_the_digest() {
    let empty = with_transfer_pak(1, None).state_digest();
    let loaded = with_transfer_pak(1, Some(mounted())).state_digest();
    let other_save = GameBoyCartridge::new(game_boy_rom(), None).unwrap();
    let other = with_transfer_pak(1, Some(other_save)).state_digest();
    let mut rumble = machine(1);
    assert!(rumble.set_extra_controller(PORT_2, Some(ControllerState::default())));
    assert!(rumble.set_extra_pak(PORT_2, Some(Accessory::RumblePak)));
    let _ = exchange(&mut rumble, PORT_2, &[1, 3, 0], 3);
    let rumble = rumble.state_digest();
    for (index, a) in [empty, loaded, other, rumble].iter().enumerate() {
        for b in [empty, loaded, other, rumble].iter().skip(index + 1) {
            assert_ne!(a, b);
        }
    }
}

#[test]
fn port_1_holds_a_transfer_pak_from_launch() {
    let mut rom = vec![0; 0x1000 + 12 * TRANSFER.len() * 4];
    rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (bytes, word) in rom[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(TRANSFER.repeat(12))
    {
        *bytes = word.to_be_bytes();
    }
    let image = CartridgeImage::from_bytes(rom).unwrap();
    let mut machine =
        Machine::load_cartridge_test_program_with_transfer_pak(image, ENTRY, Some(mounted()))
            .unwrap();
    assert_eq!(machine.extra_transfer_pak(PORT_2), None);
    assert_eq!(machine.cartridge_controller_pak(), None);
    assert_eq!(machine.cartridge_rumble_motor(), None);
    let (_, reply) = exchange(&mut machine, PORT_1, &[1, 3, 0], 3);
    assert_eq!(reply, [5, 0, 3]);
    let set = |machine: &mut Machine, address, value| {
        write_port_block(machine, PORT_1, address, [value; 32]);
    };
    set(&mut machine, 0x8000, 0x84);
    set(&mut machine, 0xb000, 1);
    assert_eq!(read_port_block(&mut machine, PORT_1, 0xb000)[0], 0x8d);
    set(&mut machine, 0xa000, 0);
    let header = read_port_block(&mut machine, PORT_1, 0xc140);
    assert_eq!(header[7..10], [0x03, 0x02, 0x02]);
    set(&mut machine, 0xc000, 0x0a);
    set(&mut machine, 0xa000, 2);
    set(&mut machine, 0xe040, 0x5c);
    let cartridge = machine.cartridge_transfer_pak().unwrap().unwrap();
    assert_eq!(cartridge.save().unwrap()[0x40..0x60], [0x5c; 32]);

    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    assert_eq!(replay.state_digest(), machine.state_digest());
    assert_eq!(
        replay.cartridge_transfer_pak(),
        machine.cartridge_transfer_pak()
    );
}

#[test]
fn inserting_a_used_cartridge_starts_its_mapper_at_power_on() {
    let mut machine = with_transfer_pak(12, Some(mounted()));
    set(&mut machine, 0x8000, 0x84);
    set(&mut machine, 0xb000, 1);
    set(&mut machine, 0xa000, 0);
    set(&mut machine, 0xe000, 6);
    let used = machine.extra_transfer_pak(PORT_2).unwrap().unwrap().clone();
    // The same cartridge moved to port 3 carries its RAM but not its bank.
    let port_3 = 2;
    assert!(machine.set_extra_controller(port_3, Some(ControllerState::default())));
    assert!(machine.set_extra_pak(port_3, Some(Accessory::TransferPak(Some(used)))));
    let fresh = with_transfer_pak(1, Some(mounted()));
    assert_eq!(
        machine.extra_transfer_pak(port_3),
        fresh.extra_transfer_pak(PORT_2)
    );
}

#[test]
fn an_mbc3_timer_latches_and_takes_writes_through_the_pak() {
    // MBC3+TIMER+RAM+BATTERY, 128 KiB ROM, 32 KiB RAM.
    let mut rom = game_boy_rom().to_vec();
    rom[0x147] = 0x10;
    rom[0x149] = 0x03;
    let start = GameBoyClock {
        seconds: 30,
        minutes: 59,
        hours: 23,
        days: 0x1ff,
        ..GameBoyClock::default()
    };
    let cartridge = GameBoyCartridge::new(rom.into(), None)
        .unwrap()
        .with_clock(start)
        .unwrap();
    let mut machine = with_transfer_pak(20, Some(cartridge));
    set(&mut machine, 0x8000, 0x84);
    set(&mut machine, 0xb000, 1);
    // Pan Docs MBC3: 0x0A at 0000 enables RAM and the RTC, 08–0C at 4000
    // select a register at A000, and writing 0 then 1 at 6000 latches.
    set(&mut machine, 0xa000, 0);
    set(&mut machine, 0xc000, 0x0a);
    set(&mut machine, 0xa000, 1);
    set(&mut machine, 0xc000, 0x0c); // GB 4000: select DH
    set(&mut machine, 0xa000, 2);
    // Day bit 8 set, not halted, no carry.
    assert_eq!(read_block(&mut machine, 0xe000), [0x01; 32]);
    set(&mut machine, 0xa000, 1);
    set(&mut machine, 0xc000, 0x08); // GB 4000: select seconds
    set(&mut machine, 0xa000, 2);
    assert_eq!(read_block(&mut machine, 0xe000), [30; 32]);
    // A write changes the running seconds; reads keep the latched copy
    // until a 0-then-1 latch.
    set(&mut machine, 0xe000, 45);
    assert_eq!(read_block(&mut machine, 0xe000), [30; 32]);
    set(&mut machine, 0xa000, 1);
    set(&mut machine, 0xe000, 0); // GB 6000
    set(&mut machine, 0xe000, 1);
    set(&mut machine, 0xa000, 2);
    assert_eq!(read_block(&mut machine, 0xe000), [45; 32]);
    // The running clock counts guest time: one second per nominal tick
    // second, carrying past day 511 into the day-carry flag.
    let cartridge = machine.extra_transfer_pak(PORT_2).unwrap().unwrap();
    let now = machine.observe_cpu().time.ticks();
    let later = cartridge
        .clock_at(GuestTime::from_ticks(now + 15 * GUEST_TICKS_PER_SECOND))
        .unwrap();
    assert_eq!(
        (later.seconds, later.minutes, later.hours, later.days),
        (0, 0, 0, 0)
    );
    assert!(later.day_carry);
}

#[test]
fn the_mbc3_timer_counts_the_guest_time_of_each_pak_access() {
    let mut rom = game_boy_rom().to_vec();
    rom[0x147] = 0x0f; // MBC3+TIMER+BATTERY
    rom[0x149] = 0x00;
    // One tick short of the next second when the Pak is inserted.
    let start = GameBoyClock {
        seconds: 30,
        subsecond_ticks: GUEST_TICKS_PER_SECOND - 1,
        ..GameBoyClock::default()
    };
    let cartridge = GameBoyCartridge::new(rom.into(), None)
        .unwrap()
        .with_clock(start)
        .unwrap();
    let mut machine = with_transfer_pak(16, Some(cartridge));
    set(&mut machine, 0x8000, 0x84);
    set(&mut machine, 0xb000, 1);
    set(&mut machine, 0xa000, 0);
    set(&mut machine, 0xc000, 0x0a);
    set(&mut machine, 0xa000, 1);
    set(&mut machine, 0xc000, 0x08); // select seconds
    set(&mut machine, 0xe000, 0); // latch at guest time after insertion
    set(&mut machine, 0xe000, 1);
    set(&mut machine, 0xa000, 2);
    // The latch ran ticks after the insertion, past the second boundary.
    assert_eq!(read_block(&mut machine, 0xe000), [31; 32]);
}
