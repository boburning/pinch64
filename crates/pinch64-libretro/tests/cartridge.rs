// SPDX-License-Identifier: GPL-3.0-or-later

//! Cartridge content through the core's C entry points, driven here as a
//! frontend would. The image is libdragon's compatibility IPL3
//! (`pinch64-core/tests/fixtures`) followed by a hand-assembled guest that adds
//! one to the first SRAM word through PI DMA, optionally fills a framebuffer
//! through the RDP, and idles. Erased SRAM reads all ones, so a guest that
//! starts from an erased save leaves zero.
//!
//! The frontend owns the save file: it writes the file it loaded into
//! `RETRO_MEMORY_SAVE_RAM` after `retro_load_game` and reads that memory back to
//! write the file. These tests stand in for the file with the memory itself.
//! Its layout is Mupen64Plus-Next's `save_memory_data`
//! (`libretro/libretro_memory.h` at `8623e490`): EEPROM `0x800`, four
//! Controller Paks of `0x8000`, SRAM `0x8000`, FlashRAM `0x20000`, with SRAM
//! and FlashRAM stored as little-endian host words (`^S8`), so each 32-bit
//! word's bytes are reversed from cartridge order. Controller 1 holds a
//! Controller Pak unless its option says otherwise, and controller *n*'s Pak
//! is kept bytewise in the *n*th Pak region. Each region starts with a
//! formatted, empty card and takes the frontend's bytes when a file is loaded.

use pinch64_libretro::retro;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_char, c_int, c_uint, c_void};
use std::sync::{Mutex, MutexGuard};

const COMPAT_IPL3: &[u8; 4096] =
    include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
/// Mupen64Plus-Next's `sizeof(save_memory_data)`.
const SAVE_MEMORY_BYTES: usize = 0x800 + 4 * 0x8000 + 0x8000 + 0x2_0000;
/// Its `mempack[0]` member: Controller Pak 1.
const PAK: std::ops::Range<usize> = 0x800..0x8800;
/// Its `mempack[1]` member: Controller Pak 2.
const PAK_2: std::ops::Range<usize> = 0x8800..0x1_0800;
/// The whole `mempack[4]` member.
const PAKS: std::ops::Range<usize> = 0x800..0x2_0800;
/// The Pak byte the pak guest counts in: the first of its last 32-byte block,
/// address 0x7fe0 with CRC5 0x0c (N64brew Joybus rev. 5942).
const PAK_COUNTER: usize = PAK.start + 0x7fe0;
/// PIF frames for the pak guest: status, read and write, then the reply.
const PAK_FRAMES: u32 = 0xe00;
const PIF_REPLY: u32 = 0xf00;
/// Its `sram` member.
const SRAM: std::ops::Range<usize> = 0x2_0800..0x2_8800;
/// Its `flashram` member.
const FLASH: std::ops::Range<usize> = 0x2_8800..SAVE_MEMORY_BYTES;
/// RDRAM buffer for the SRAM word, after the guest code at 0x400.
const BUFFER: u32 = 0xc00;
const FB: u32 = 0x0010_0000;
const RDP_LIST: u32 = 0xd00;
/// Enough requests for IPL3 and the guest's SRAM update, with room to spare.
const RUNS: usize = 4;

/// `lui`/`ori` of `value` into t1, then `sw t1, offset(t0)`.
fn store(offset: u32, value: u32) -> [u32; 3] {
    [
        0x3c09_0000 | value >> 16,
        0x3529_0000 | value & 0xffff,
        0xad09_0000 | offset,
    ]
}

fn pi_wait() -> [u32; 6] {
    [
        0x8d0c_0010, // poll PI_STATUS.DMA_BUSY
        0x318c_0001,
        0x1580_fffd,
        0,
        0x340c_0002,
        0xad0c_0010, // clear the PI interrupt
    ]
}

/// Libdragon `vi_ntsc_p` (src/vi.h at e356bf3f), 16-bit output.
fn configure_ntsc_vi(code: &mut Vec<u32>) {
    code.push(0x3c08_a440); // lui t0, VI
    for (offset, value) in [
        (0x04, FB),
        (0x08, 640),
        (0x14, 0x03e5_2239),
        (0x18, 0x0000_020d),
        (0x1c, 0x0000_0c15),
        (0x20, 0x0c15_0c15),
        (0x24, 0x006c_02ec),
        (0x28, 0x0025_01ff),
        (0x2c, 0x000e_0204),
        (0x30, 0x400),
        (0x34, 0x400),
        (0x00, 0x3302),
    ] {
        code.extend(store(offset, value));
    }
}

#[derive(Clone, Copy)]
struct Parts {
    /// Declare 32 KiB SRAM and add one to its first word.
    count: bool,
    /// Fill a 640-pixel 16-bit framebuffer at `FB` through the RDP.
    fill: bool,
    /// Add one to the first byte of the Controller Pak's last block.
    pak: bool,
    /// Start a Rumble Pak's motor as libultra `osMotorStart` does.
    rumble: bool,
    /// Poll all four controller ports and copy the 32-byte reply to SRAM.
    ports: bool,
    /// Play through AI at [`FIRST_DACRATE`], wait for the buffer to finish,
    /// then play it again at [`SECOND_DACRATE`].
    audio: bool,
    /// After `audio`, stay silent for more than a field, then play the
    /// buffer once more at [`FIRST_DACRATE`].
    replay: bool,
}

/// RDRAM address of the stereo buffer, after the PIF exchange buffers.
const AUDIO_BUFFER: u32 = 0x1000;
/// Number of stereo frames in the short audio guest's buffer.
const AUDIO_FRAMES: u32 = 64;
/// About 31.96 kHz, then about 22.05 kHz (DACRATE + 1 VI clocks per sample
/// of 48,681,818 Hz).
const FIRST_DACRATE: u32 = 1522;
const SECOND_DACRATE: u32 = 2207;

/// Program AI to play the buffer once at `dacrate` and wait until it is done.
fn play_buffer(dacrate: u32, frames: u32) -> Vec<u32> {
    let mut code = vec![0x3c08_a450]; // lui t0, AI
    for (offset, value) in [
        (0x10, dacrate),
        (0x14, 15), // AI_BITRATE
        (0x08, 1),  // AI_CONTROL: DMA enable
        (0x00, AUDIO_BUFFER),
        (0x04, 4 * frames), // AI_LEN starts the buffer
    ] {
        code.extend(store(offset, value));
    }
    code.extend([
        0x8d0c_0004, // lw t4, AI_LEN: the bytes left in the buffer
        0x1580_fffe, // bnez t4, back one
        0,
    ]);
    code
}

fn build(parts: Parts) -> Vec<u8> {
    build_on(parts, 0)
}

/// `build`, with the Pak and rumble frames addressed to controller
/// `channel + 1`.
fn build_on(parts: Parts, channel: usize) -> Vec<u8> {
    build_guest(parts, channel, AUDIO_FRAMES, false)
}

fn build_guest(parts: Parts, channel: usize, audio_frames: u32, repeat_pak: bool) -> Vec<u8> {
    let mut code = Vec::new();
    if parts.count {
        code.extend([
            0x3c08_a460,          // lui t0, PI
            0x3c09_0800,          // t1 = SRAM, PI address 0x0800_0000
            0x340a_0000 | BUFFER, // t2 = RDRAM buffer
            0x340b_0003,          // t3 = four bytes minus one
            0xad0a_0000,          // PI_DRAM_ADDR
            0xad09_0004,          // PI_CART_ADDR
            0xad0b_000c,          // PI_WR_LEN copies SRAM to RDRAM
        ]);
        code.extend(pi_wait());
        code.extend([
            0x3c0d_a000,          // t5 = uncached RDRAM
            0x8dae_0000 | BUFFER, // lw t6, buffer
            0x25ce_0001,          // addiu t6, t6, 1
            0xadae_0000 | BUFFER, // sw t6, buffer
            0xad0a_0000,          // PI_DRAM_ADDR
            0xad09_0004,          // PI_CART_ADDR
            0xad0b_0008,          // PI_RD_LEN copies RDRAM to SRAM
        ]);
        code.extend(pi_wait());
    }
    configure_ntsc_vi(&mut code);
    // N64brew "Reality Display Processor/Commands" rev. 5947 encodings.
    let list = [
        0x3f10_027f, // SET_COLOR_IMAGE RGBA 16-bit, width 640
        FB,
        0x2d00_0000, // SET_SCISSOR (0, 0) to (639.0, 240.0)
        0x009f_c3c0,
        0x2f30_0000, // SET_OTHER_MODES, FILL cycle
        0,
        0x3700_0000, // SET_FILL_COLOR, RGBA 5/5/5/1 red twice
        0xf801_f801,
        0x369f_c3bc, // FILL_RECTANGLE (0, 0) to (639, 239)
        0,
        0x2900_0000, // SYNC_FULL
        0,
    ];
    // Before any RDP work, which halts a core without a renderer.
    if parts.rumble {
        code.extend(pif_exchange(PAK_FRAMES));
        code.extend(pif_exchange(PAK_FRAMES + 0x40));
        if parts.fill {
            // Spin past a field start, so the motor runs before the halt.
            code.extend([
                0x3c0b_0010, // lui t3, 0x10
                0x256b_ffff, // addiu t3, t3, -1
                0x1560_fffe, // bnez t3, back one
                0,
            ]);
        }
    }
    if parts.fill {
        code.push(0x3c08_a410); // lui t0, DPC
        code.extend(store(0x00, RDP_LIST));
        code.extend(store(0x04, RDP_LIST + 4 * list.len() as u32));
    }
    if parts.pak {
        let start = code.len();
        code.extend(count_pak(channel as u32, 0));
        if repeat_pak {
            // Leave idle SI time between counter transactions. Branch back
            // to the next Identify without repeating the SRAM boot count.
            code.extend([0x3c0c_0004, 0x258c_ffff, 0x1580_fffe, 0]);
            let offset = (start as i16 - code.len() as i16 - 1) as u16;
            code.extend([0x1000_0000 | u32::from(offset), 0]);
        }
    }
    if parts.ports {
        code.extend(pif_exchange(PAK_FRAMES));
        code.extend([
            0x3c08_a460,             // lui t0, PI
            0x3409_0000 | PIF_REPLY, // t1 = the reply
            0x3c0a_0800,             // t2 = SRAM, PI address 0x0800_0000
            0x340b_001f,             // t3 = 32 bytes minus one
            0xad09_0000,             // PI_DRAM_ADDR
            0xad0a_0004,             // PI_CART_ADDR
            0xad0b_0008,             // PI_RD_LEN copies RDRAM to SRAM
        ]);
        code.extend(pi_wait());
    }
    if parts.audio {
        code.extend(play_buffer(FIRST_DACRATE, audio_frames));
        code.extend(play_buffer(SECOND_DACRATE, audio_frames));
    }
    if parts.replay {
        // About 5.2 million CPU cycles: more than three NTSC fields (about
        // 1.56 million each at 93.75 MHz), so at least two whole fields are
        // silent whatever the field phase.
        code.extend([
            0x3c0c_0028, // lui t4, 0x28: 2.6 million iterations
            0x258c_ffff, // addiu t4, t4, -1
            0x1580_fffe, // bnez t4, back one
            0,
        ]);
        code.extend(play_buffer(FIRST_DACRATE, audio_frames));
    }
    code.extend([0x1000_ffff, 0]); // idle
    assert!(0x400 + 4 * code.len() as u32 <= BUFFER);
    code.resize(((RDP_LIST - 0x400) / 4) as usize, 0);
    code.extend(list);
    if parts.pak {
        code.resize(((PAK_FRAMES - 0x400) / 4) as usize, 0);
        code.extend(pak_counter_frames(channel, 0x7fe0));
        code.resize(((PIF_REPLY + 0x40 - 0x400) / 4) as usize, 0);
    }
    if parts.rumble {
        code.resize(((PAK_FRAMES - 0x400) / 4) as usize, 0);
        code.extend(pif_frame(channel, &[1, 3, 0], 3)); // controller status
        // 32 bytes of 1 to 0xc000, whose CRC5 is 0x1b (libdragon's table).
        let mut motor = [1; 37];
        motor[..5].copy_from_slice(&[35, 1, 3, 0xc0, 0x1b]);
        code.extend(pif_frame(channel, &motor, 1));
        code.resize(((PIF_REPLY + 0x40 - 0x400) / 4) as usize, 0);
    }
    if parts.ports {
        // Libultra's osContStartReadData frame: a NOP, then a poll, per port.
        let mut frame = [0; 64];
        for packet in frame[..32].as_chunks_mut::<8>().0 {
            *packet = [0xff, 1, 4, 1, 0xff, 0xff, 0xff, 0xff];
        }
        frame[32] = 0xfe;
        frame[63] = 1;
        code.resize(((PAK_FRAMES - 0x400) / 4) as usize, 0);
        code.extend(
            frame
                .as_chunks::<4>()
                .0
                .iter()
                .map(|word| u32::from_be_bytes(*word)),
        );
        code.resize(((PIF_REPLY + 0x40 - 0x400) / 4) as usize, 0);
    }
    if parts.audio {
        code.resize(((AUDIO_BUFFER - 0x400) / 4) as usize, 0);
        code.extend((0..audio_frames).map(|n| 0x1000_0000 | n << 8));
    }
    compatibility_rom(code, parts.count || parts.ports)
}

fn compatibility_rom(code: Vec<u32>, sram: bool) -> Vec<u8> {
    let mut rom = COMPAT_IPL3.to_vec();
    rom[0x10..0x14].copy_from_slice(&(4 * code.len() as u32).to_be_bytes());
    if sram {
        // Libdragon's header extension: 32 KiB SRAM.
        rom[0x3c..0x40].copy_from_slice(b"EDE\x30");
    }
    rom.extend(code.into_iter().flat_map(u32::to_be_bytes));
    rom
}

/// A PIF frame for `channel`: a skip byte for each channel before it,
/// `packet`, `reply` bytes, the end marker and the PIF configure bit, as
/// big-endian words.
fn pif_frame(channel: usize, packet: &[u8], reply: usize) -> Vec<u32> {
    let mut frame = [0; 64];
    frame[channel..channel + packet.len()].copy_from_slice(packet);
    frame[channel + packet.len() + reply] = 0xfe;
    frame[63] = 1;
    frame
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_be_bytes)
        .collect()
}

// libdragon `joybus_accessory_calculate_addr_checksum`.
fn checksummed(address: u16) -> [u8; 2] {
    const XOR: [u16; 16] = [
        0x00, 0x00, 0x00, 0x00, 0x00, 0x15, 0x1f, 0x0b, 0x16, 0x19, 0x07, 0x0e, 0x1c, 0x0d, 0x1a,
        0x01,
    ];
    let checksum = (5..16)
        .filter(|bit| address >> bit & 1 != 0)
        .fold(0, |checksum, bit| checksum ^ XOR[bit]);
    (address | checksum & 0x1f).to_be_bytes()
}

/// Exchange the PIF frame at `frame`, storing the reply at `PIF_REPLY`.
fn pif_exchange(frame: u32) -> Vec<u32> {
    let wait = [
        0x8d0b_0018, // poll SI_STATUS busy bits
        0x316b_0003,
        0x1560_fffd,
        0,
        0xad00_0018, // acknowledge SI
    ];
    let mut code = vec![
        0x3c08_a480, // lui t0, SI
        0x3c0a_1fc0, // t2 = PIF RAM
        0x354a_07c0,
        0x3409_0000 | frame, // t1 = frame
        0xad09_0000,         // SI_DRAM_ADDR
        0xad0a_0010,         // SI_PIF_ADDR_WR64B
    ];
    code.extend(wait);
    code.extend([
        0x3409_0000 | PIF_REPLY,
        0xad09_0000, // SI_DRAM_ADDR
        0xad0a_0004, // SI_PIF_ADDR_RD64B
    ]);
    code.extend(wait);
    code
}

/// Identify the Pak, read a block, and write the last block.
fn pak_counter_frames(channel: usize, read_address: u16) -> Vec<u32> {
    let [high, low] = checksummed(read_address);
    let mut frames = pif_frame(channel, &[1, 3, 0], 3);
    frames.extend(pif_frame(channel, &[3, 33, 2, high, low], 33));
    let mut write = [0; 37];
    write[..5].copy_from_slice(&[35, 1, 3, 0x7f, 0xec]);
    frames.extend(pif_frame(channel, &write, 1));
    frames
}

/// Copy one byte from a Pak read into the first byte of the last block,
/// adding one and writing the rest of that block as zero.
fn count_pak(channel: u32, reply_byte: u32) -> Vec<u32> {
    let (status, read, write) = (PAK_FRAMES, PAK_FRAMES + 0x40, PAK_FRAMES + 0x80);
    let reply = PIF_REPLY + channel + 5 + reply_byte;
    let mut code = pif_exchange(status);
    code.extend(pif_exchange(read));
    code.extend([
        0x3c0d_a000,                         // t5 = uncached RDRAM
        0x91ae_0000 | reply,                 // lbu t6, the selected byte
        0x25ce_0001,                         // addiu t6, t6, 1
        0xa1ae_0000 | (write + channel + 5), // sb t6, into the write frame
    ]);
    code.extend(pif_exchange(write));
    code
}

/// Check every byte outside `skip` against an independent empty-card image.
/// The layout comes from N64brew Controller Pak rev. 5635 and libreultra's
/// `src/io/controller.h` at 1aca5c13ca041cef86f8dc194b727361dad9c09b.
fn fresh_except(save: &[u8], skip: std::ops::Range<usize>) -> bool {
    assert!(save.len() >= SAVE_MEMORY_BYTES);
    let mut expected = vec![0xff; save.len()];
    let mut allocation = [0; 256];
    // 123 allocatable pages, each marked free (0x0003). The sum modulo 256 is 0x71.
    allocation[1] = 0x71;
    allocation[10..].as_chunks_mut::<2>().0.fill([0, 3]);
    for (port, card) in expected[PAKS].chunks_exact_mut(PAK.len()).enumerate() {
        card.fill(0); // Includes 16 empty notes and all data pages.
        // Port serial, sum (serial + 0x0001 + 0x0100), inverse (0xfff2 - sum).
        let (serial, sum, inverse) = [
            (1, 0x02, 0xf0),
            (2, 0x03, 0xef),
            (3, 0x04, 0xee),
            (4, 0x05, 0xed),
        ][port];
        let mut id = [0; 32];
        id[15] = serial;
        id[24..].copy_from_slice(&[0, 1, 1, 0, 1, sum, 0xfe, inverse]);
        for offset in [0x20, 0x60, 0x80, 0xc0] {
            card[offset..offset + 32].copy_from_slice(&id);
        }
        for table in card[0x100..0x300].as_chunks_mut::<256>().0 {
            *table = allocation;
        }
    }
    save[..skip.start] == expected[..skip.start] && save[skip.end..] == expected[skip.end..]
}

fn counter() -> Vec<u8> {
    build(Parts {
        count: true,
        fill: false,
        pak: false,
        rumble: false,
        ports: false,
        audio: false,
        replay: false,
    })
}

/// Count boots in SRAM and record the detected RAM size and two RAM words.
/// The base console has no chip at 7 MiB, so the write is dropped and the
/// read returns zero (`production_ipl3_discovers_and_maps_the_expansion_pak`).
fn expansion_probe() -> Vec<u8> {
    let mut code = vec![0x3c08_a460]; // lui t0, PI
    code.extend(store(0x00, BUFFER));
    code.extend(store(0x04, 0x0800_0000)); // SRAM base
    code.extend(store(0x0c, 3)); // PI_WR_LEN reads the boot count
    code.extend(pi_wait());
    code.extend([
        0x3c08_a000,                // lui t0, uncached RDRAM
        0x8d0a_0000 | BUFFER,       // lw t2, boot count
        0x254a_0001,                // addiu t2, t2, 1
        0xad0a_0000 | BUFFER,       // sw t2, boot count
        0x8d0a_0318,                // lw t2, RAM size written by compat IPL3
        0xad0a_0000 | (BUFFER + 4), // sw t2, result word 2
        0x3c08_a030,                // lui t0, uncached 3 MiB
    ]);
    code.extend(store(0, 0x1357_9bdf));
    code.push(0x3c08_a070); // lui t0, uncached 7 MiB
    code.extend(store(0, 0x2468_ace0));
    code.extend([
        0x8d0d_0000,                 // lw t5, upper word
        0x3c08_a030,                 // lui t0, uncached 3 MiB
        0x8d0e_0000,                 // lw t6, lower word, which must be distinct
        0x3c08_a000,                 // lui t0, uncached RDRAM
        0xad0e_0000 | (BUFFER + 8),  // sw t6, result word 3
        0xad0d_0000 | (BUFFER + 12), // sw t5, result word 4
        0x3c08_a460,                 // lui t0, PI
    ]);
    code.extend(store(0x00, BUFFER));
    code.extend(store(0x04, 0x0800_0000));
    code.extend(store(0x08, 15)); // PI_RD_LEN writes the four result words to SRAM
    code.extend(pi_wait());
    code.extend([0x1000_ffff, 0]); // idle
    compatibility_rom(code, true)
}

// The libretro side. The core keeps one instance in process globals, as
// libretro specifies, so these tests take turns.

unsafe extern "C" {
    fn retro_set_environment(callback: Option<unsafe extern "C" fn(c_uint, *mut c_void) -> bool>);
    fn retro_set_video_refresh(
        callback: Option<unsafe extern "C" fn(*const c_void, c_uint, c_uint, usize)>,
    );
    fn retro_set_audio_sample_batch(
        callback: Option<unsafe extern "C" fn(*const i16, usize) -> usize>,
    );
    fn retro_set_input_poll(callback: Option<unsafe extern "C" fn()>);
    fn retro_set_input_state(
        callback: Option<unsafe extern "C" fn(c_uint, c_uint, c_uint, c_uint) -> i16>,
    );
    fn retro_init();
    fn retro_deinit();
    fn retro_set_controller_port_device(port: c_uint, device: c_uint);
    fn retro_load_game(game: *const GameInfo) -> bool;
    fn retro_load_game_special(kind: c_uint, info: *const GameInfo, count: usize) -> bool;
    fn retro_unload_game();
    fn retro_run();
    fn retro_reset();
    fn retro_serialize_size() -> usize;
    fn retro_serialize(data: *mut c_void, size: usize) -> bool;
    fn retro_unserialize(data: *const c_void, size: usize) -> bool;
    fn retro_cheat_reset();
    fn retro_cheat_set(index: c_uint, enabled: bool, code: *const c_char);
    fn retro_get_memory_data(id: c_uint) -> *mut c_void;
    fn retro_get_memory_size(id: c_uint) -> usize;
    fn retro_get_system_av_info(info: *mut AvInfo);
    fn retro_get_region() -> c_uint;
}

/// `struct retro_system_av_info` from libretro.h.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct AvInfo {
    base_width: c_uint,
    base_height: c_uint,
    max_width: c_uint,
    max_height: c_uint,
    aspect_ratio: f32,
    fps: f64,
    sample_rate: f64,
}

/// `struct retro_subsystem_memory_info` from libretro.h.
#[repr(C)]
struct SubsystemMemory {
    extension: *const c_char,
    kind: c_uint,
}

/// `struct retro_subsystem_rom_info` from libretro.h.
#[repr(C)]
struct SubsystemRom {
    desc: *const c_char,
    valid_extensions: *const c_char,
    need_fullpath: bool,
    block_extract: bool,
    required: bool,
    memory: *const SubsystemMemory,
    num_memory: c_uint,
}

/// `struct retro_subsystem_info` from libretro.h.
#[repr(C)]
struct SubsystemInfo {
    desc: *const c_char,
    ident: *const c_char,
    roms: *const SubsystemRom,
    num_roms: c_uint,
    id: c_uint,
}

/// A declared ROM: description, extensions, whether required, and its
/// memories' extensions and types.
type DeclaredRom = (String, String, bool, Vec<(String, c_uint)>);

/// What the core declared with `SET_SUBSYSTEM_INFO`: each subsystem's
/// description, identifier, id and ROMs.
type DeclaredSubsystem = (String, String, c_uint, Vec<DeclaredRom>);

static SUBSYSTEMS: Mutex<Vec<DeclaredSubsystem>> = Mutex::new(Vec::new());

/// Each `SET_SYSTEM_AV_INFO` proposal and the AV info read during the callback.
static AV_ANNOUNCEMENTS: Mutex<Vec<(AvInfo, AvInfo)>> = Mutex::new(Vec::new());
static ACCEPT_AV_INFO: Mutex<bool> = Mutex::new(true);
static RESTARTED_FRAMES: Mutex<usize> = Mutex::new(0);

unsafe extern "C" fn restarted_video(_: *const c_void, _: c_uint, _: c_uint, _: usize) {
    *RESTARTED_FRAMES.lock().unwrap() += 1;
}

fn take_av_announcements() -> Vec<(AvInfo, AvInfo)> {
    std::mem::take(&mut *AV_ANNOUNCEMENTS.lock().unwrap())
}

/// `struct retro_message` and `struct retro_message_ext` from libretro.h.
#[repr(C)]
struct Message {
    text: *const c_char,
    frames: c_uint,
}

#[repr(C)]
struct ExtendedMessage {
    text: *const c_char,
    duration: c_uint,
    priority: c_uint,
    level: c_int,
    target: c_int,
    kind: c_int,
    progress: i8,
}

struct Notification {
    text: String,
    duration: c_uint,
    details: Option<(c_int, c_int, c_int)>,
    save_size: usize,
}

#[derive(Default)]
struct MessageFrontend {
    restart_video_on_message: bool,
    version: Option<c_uint>,
    accepts_extended: bool,
    accepts_legacy: bool,
    commands: Vec<c_uint>,
    notifications: Vec<Notification>,
}

static MESSAGES: Mutex<Option<MessageFrontend>> = Mutex::new(None);

/// `struct retro_game_info` from libretro.h.
#[repr(C)]
struct GameInfo {
    path: *const c_char,
    data: *const c_void,
    size: usize,
    meta: *const c_char,
}

// libretro.h values used by this frontend.
const MEMORY_SAVE_RAM: c_uint = 0;
const MEMORY_RTC: c_uint = 1;
const MEMORY_SYSTEM_RAM: c_uint = 2;
const ENVIRONMENT_SET_MESSAGE: c_uint = 6;
const ENVIRONMENT_SET_PIXEL_FORMAT: c_uint = 10;
const ENVIRONMENT_SET_INPUT_DESCRIPTORS: c_uint = 11;
const ENVIRONMENT_SET_SYSTEM_AV_INFO: c_uint = 32;
const ENVIRONMENT_GET_VARIABLE: c_uint = 15;
const ENVIRONMENT_GET_VARIABLE_UPDATE: c_uint = 17;
const ENVIRONMENT_SET_VARIABLES: c_uint = 16;
const ENVIRONMENT_GET_RUMBLE_INTERFACE: c_uint = 23;
const RUMBLE_STRONG: c_uint = 0;
const ENVIRONMENT_SET_CONTROLLER_INFO: c_uint = 35;
const ENVIRONMENT_SET_SUBSYSTEM_INFO: c_uint = 34;
const ENVIRONMENT_GET_AUDIO_VIDEO_ENABLE: c_uint = 47 | 0x1_0000;
const ENVIRONMENT_GET_MESSAGE_INTERFACE_VERSION: c_uint = 59;
const ENVIRONMENT_SET_MESSAGE_EXT: c_uint = 60;
const AV_VIDEO: c_int = 1;
const AV_AUDIO: c_int = 2;
const DEVICE_NONE: c_uint = 0;
const DEVICE_JOYPAD: c_uint = 1;
const DEVICE_MOUSE: c_uint = 2;
const DEVICE_ANALOG: c_uint = 5;
const ANALOG_LEFT: c_uint = 0;
const ANALOG_RIGHT: c_uint = 1;
const ANALOG_X: c_uint = 0;
const ANALOG_Y: c_uint = 1;
const REGION_NTSC: c_uint = 0;
const REGION_PAL: c_uint = 1;
const JOYPAD_B: c_uint = 0;
const JOYPAD_SELECT: c_uint = 2;
const JOYPAD_L3: c_uint = 14;
const JOYPAD_START: c_uint = 3;
const JOYPAD_A: c_uint = 8;
const JOYPAD_X: c_uint = 9;
const JOYPAD_L: c_uint = 10;
const JOYPAD_R2: c_uint = 13;
const JOYPAD_R3: c_uint = 15;

/// `struct retro_controller_description` and `retro_controller_info`.
#[repr(C)]
struct ControllerDescription {
    desc: *const c_char,
    id: c_uint,
}

#[repr(C)]
struct ControllerInfo {
    types: *const ControllerDescription,
    num_types: c_uint,
}

/// Frontend remap labels by libretro (port, device, index, id).
type InputNames = BTreeMap<(c_uint, c_uint, c_uint, c_uint), std::ffi::CString>;
static INPUT_NAMES: Mutex<InputNames> = Mutex::new(BTreeMap::new());

/// `struct retro_input_descriptor` from libretro.h.
#[repr(C)]
struct InputDescriptor {
    port: c_uint,
    device: c_uint,
    index: c_uint,
    id: c_uint,
    description: *const c_char,
}

/// Each port's offered device names and ids, as the core declared them.
static PORT_TYPES: Mutex<Vec<Vec<(String, c_uint)>>> = Mutex::new(Vec::new());

/// `struct retro_variable` from libretro.h.
#[repr(C)]
struct Variable {
    key: *const c_char,
    value: *const c_char,
}

// None declines the query, deliberately leaving a true value behind.
static OPTION_UPDATE: Mutex<Option<bool>> = Mutex::new(None);
/// The values this frontend gives the core's Pak options, by port, if any.
static PAK_OPTION: Mutex<[Option<&'static std::ffi::CStr>; 4]> = Mutex::new([None; 4]);
/// The value this frontend gives the core's save protection option, if any.
static PROTECT_OPTION: Mutex<Option<&'static std::ffi::CStr>> = Mutex::new(None);
/// The value this frontend gives the core's Expansion Pak option, if any.
static EXPANSION_OPTION: Mutex<Option<&'static std::ffi::CStr>> = Mutex::new(None);
static STICK_OPTION: Mutex<Option<&'static std::ffi::CStr>> = Mutex::new(None);
static EEPROM_OPTION: Mutex<Option<&'static std::ffi::CStr>> = Mutex::new(None);
static VOICE_OPTION: Mutex<Option<&'static std::ffi::CStr>> = Mutex::new(None);
/// The value of `pinch64_mouse`, or none for an unset option.
static MOUSE_OPTION: Mutex<Option<&'static std::ffi::CStr>> = Mutex::new(None);
/// The value of `pinch64_bio_sensor`, or none for an unset option.
static BIO_OPTION: Mutex<Option<&'static std::ffi::CStr>> = Mutex::new(None);
/// The value of `pinch64_debug_boards`, or none for an unset option.
static DEBUG_OPTION: Mutex<Option<&'static std::ffi::CStr>> = Mutex::new(None);
/// The GameShark button option, or `None` for its default.
static GAMESHARK_OPTION: Mutex<Option<&'static std::ffi::CStr>> = Mutex::new(None);
/// The value of `pinch64_engine`, or none for an unset option.
static ENGINE_OPTION: Mutex<Option<&'static std::ffi::CStr>> = Mutex::new(None);
/// The core options the core declared, as key and description pairs.
static DECLARED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
/// Whether this frontend offers rumble, and the calls the core made.
static DISCONNECT_DURING_START: Mutex<Option<bool>> = Mutex::new(None);
static REPLUG_SECOND: Mutex<bool> = Mutex::new(false);
static OFFER_RUMBLE: Mutex<bool> = Mutex::new(false);
/// The frontend's system directory, where the core looks for the 64DD IPL.
static SYSTEM_DIRECTORY: Mutex<Option<std::ffi::CString>> = Mutex::new(None);
/// The frontend's save directory, where the core keeps 64DD disk writes.
static SAVE_DIRECTORY: Mutex<Option<std::ffi::CString>> = Mutex::new(None);
/// The disk control interface the core offered last; `None` once withdrawn.
static DISK_CONTROL: Mutex<Option<DiskControl>> = Mutex::new(None);
static REFUSE_RUMBLE: Mutex<Option<(c_uint, c_uint, u16)>> = Mutex::new(None);
static RUMBLE: Mutex<Vec<(c_uint, c_uint, u16)>> = Mutex::new(Vec::new());

unsafe extern "C" fn set_rumble_state(port: c_uint, effect: c_uint, strength: u16) -> bool {
    let start_result = if (port, effect, strength) == ON {
        DISCONNECT_DURING_START.lock().unwrap().take()
    } else {
        None
    };
    if start_result.is_some() {
        // SAFETY: change the port before applying this start. A nested stop
        // would reach the device too early and appear before ON in the log.
        unsafe { retro_set_controller_port_device(port, DEVICE_NONE) };
    }
    RUMBLE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((port, effect, strength));
    if (port, effect, strength) == ON && std::mem::take(&mut *REPLUG_SECOND.lock().unwrap()) {
        // SAFETY: the frontend changes another port during a callback.
        unsafe {
            retro_set_controller_port_device(1, DEVICE_NONE);
            retro_set_controller_port_device(1, DEVICE_JOYPAD);
        }
    }
    // Re-enter the core as RetroArch does from other callbacks: the core must
    // hold no lock across this call.
    // SAFETY: a frontend may call this entry point from inside a callback.
    unsafe { retro_set_environment(Some(environment)) };
    if let Some(result) = start_result {
        return result;
    }
    *REFUSE_RUMBLE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        != Some((port, effect, strength))
}

/// The rumble calls so far.
fn rumble_calls() -> Vec<(c_uint, c_uint, u16)> {
    RUMBLE.lock().unwrap().clone()
}

/// Run `entry` on another thread and fail if it does not return: a lock held
/// across a frontend callback that re-enters the core deadlocks. Every later
/// test would then block on that lock, so failure exits the test process.
fn returns(core: PakCore, entry: unsafe extern "C" fn()) -> PakCore {
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // SAFETY: the test calls entry points in libretro's order, one at a time.
        unsafe { entry() };
        done.send(()).unwrap();
    });
    if finished
        .recv_timeout(std::time::Duration::from_secs(60))
        .is_err()
    {
        use std::io::Write;
        // libtest captures `eprintln!`; write to the process's stderr itself.
        let _ = writeln!(
            std::io::stderr(),
            "{}: the entry point did not return: a lock is held across a callback",
            std::thread::current().name().unwrap_or("a test")
        );
        std::process::exit(101);
    }
    core
}

static INSTANCE: Mutex<()> = Mutex::new(());
/// Per video call: its width and height, whether every pixel was black, and
/// the centre pixel (XRGB8888).
static FRAMES: Mutex<Vec<(c_uint, c_uint, bool, u32)>> = Mutex::new(Vec::new());
/// `None` means the frontend does not support this environment command.
static STATE_CONTEXT: Mutex<Option<c_uint>> = Mutex::new(None);
static AUDIO_VIDEO_ENABLE: Mutex<Option<c_int>> = Mutex::new(None);
static AUDIO_VIDEO_QUERIES: Mutex<usize> = Mutex::new(0);

unsafe extern "C" fn environment(command: c_uint, data: *mut c_void) -> bool {
    match command {
        // RETRO_ENVIRONMENT_GET_SAVESTATE_CONTEXT
        65608 => {
            let Some(context) = *STATE_CONTEXT.lock().unwrap() else {
                return false;
            };
            // SAFETY: the core supplies writable retro_savestate_context storage.
            unsafe { *data.cast::<c_uint>() = context };
            true
        }
        ENVIRONMENT_GET_MESSAGE_INTERFACE_VERSION => {
            let mut messages = MESSAGES.lock().unwrap();
            let Some(messages) = messages.as_mut() else {
                return false;
            };
            messages.commands.push(command);
            let Some(version) = messages.version else {
                return false;
            };
            // SAFETY: libretro specifies writable unsigned storage for this query.
            unsafe { *data.cast::<c_uint>() = version };
            true
        }
        ENVIRONMENT_SET_MESSAGE | ENVIRONMENT_SET_MESSAGE_EXT => {
            let mut messages = MESSAGES.lock().unwrap();
            let Some(messages) = messages.as_mut() else {
                return false;
            };
            let extended = command == ENVIRONMENT_SET_MESSAGE_EXT;
            // SAFETY: these commands supply their corresponding message struct
            // with a NUL-terminated message that lives through the callback.
            let (text, duration, details) = unsafe {
                let (pointer, duration, details) = if extended {
                    let message = &*data.cast::<ExtendedMessage>();
                    (
                        message.text,
                        message.duration,
                        Some((message.level, message.target, message.kind)),
                    )
                } else {
                    let message = &*data.cast::<Message>();
                    (message.text, message.frames, None)
                };
                (
                    std::ffi::CStr::from_ptr(pointer)
                        .to_string_lossy()
                        .into_owned(),
                    duration,
                    details,
                )
            };
            // SAFETY: the loaded core is still on its turn and the frontend
            // queries the published save size from inside the notification.
            let save_size = unsafe { retro_get_memory_size(MEMORY_SAVE_RAM) };
            messages.commands.push(command);
            if messages.restart_video_on_message {
                // SAFETY: the replacement has the libretro video signature.
                unsafe { retro_set_video_refresh(Some(restarted_video)) };
            }
            messages.notifications.push(Notification {
                text,
                duration,
                details,
                save_size,
            });
            if extended {
                messages.accepts_extended
            } else {
                messages.accepts_legacy
            }
        }
        ENVIRONMENT_SET_VARIABLES => {
            let mut variable = data.cast::<Variable>();
            // SAFETY: the core passes an array of `retro_variable` ending in a
            // null key, with NUL-terminated strings, alive for the call.
            unsafe {
                while !(*variable).key.is_null() {
                    let text = |pointer| {
                        std::ffi::CStr::from_ptr(pointer)
                            .to_string_lossy()
                            .into_owned()
                    };
                    DECLARED
                        .lock()
                        .unwrap()
                        .push((text((*variable).key), text((*variable).value)));
                    variable = variable.add(1);
                }
            }
            true
        }
        ENVIRONMENT_GET_VARIABLE_UPDATE => {
            let mut update = OPTION_UPDATE.lock().unwrap();
            // SAFETY: libretro supplies a writable bool. Re-enter the memory
            // query to ensure option polling does not hold the session lock.
            unsafe {
                *data.cast::<bool>() = update.unwrap_or(true);
                let _ = retro_get_memory_size(MEMORY_SAVE_RAM);
            }
            if update.is_some() {
                *update = Some(false);
                true
            } else {
                false
            }
        }
        ENVIRONMENT_GET_VARIABLE => {
            // SAFETY: the core passes a writable `retro_variable` with a
            // NUL-terminated key.
            let variable = unsafe { &mut *data.cast::<Variable>() };
            // SAFETY: as above.
            let key = unsafe { std::ffi::CStr::from_ptr(variable.key) };
            let value = if key == c"pinch64_protect_saves" {
                *PROTECT_OPTION.lock().unwrap()
            } else if key == c"pinch64_expansion_pak" {
                *EXPANSION_OPTION.lock().unwrap()
            } else if key == c"pinch64_stick_deadzone" {
                *STICK_OPTION.lock().unwrap()
            } else if key == c"pinch64_homebrew_eeprom" {
                *EEPROM_OPTION.lock().unwrap()
            } else if key == c"pinch64_voice_unit" {
                *VOICE_OPTION.lock().unwrap()
            } else if key == c"pinch64_mouse" {
                *MOUSE_OPTION.lock().unwrap()
            } else if key == c"pinch64_bio_sensor" {
                *BIO_OPTION.lock().unwrap()
            } else if key == c"pinch64_debug_boards" {
                *DEBUG_OPTION.lock().unwrap()
            } else if key == c"pinch64_gameshark_button" {
                *GAMESHARK_OPTION.lock().unwrap()
            } else if key == c"pinch64_engine" {
                *ENGINE_OPTION.lock().unwrap()
            } else {
                let port = [
                    c"pinch64_pak1",
                    c"pinch64_pak2",
                    c"pinch64_pak3",
                    c"pinch64_pak4",
                ]
                .iter()
                .position(|&known| known == key)
                .unwrap_or_else(|| panic!("an unknown option {key:?}"));
                PAK_OPTION.lock().unwrap()[port]
            };
            let Some(value) = value else {
                return false;
            };
            variable.value = value.as_ptr();
            true
        }
        ENVIRONMENT_SET_INPUT_DESCRIPTORS => {
            let mut descriptor = data.cast::<InputDescriptor>();
            let mut names = InputNames::new();
            // SAFETY: the core passes a terminated array of descriptors with
            // NUL-terminated labels. Copy them while the callback is active.
            unsafe {
                while !(*descriptor).description.is_null() {
                    let d = &*descriptor;
                    let name = std::ffi::CStr::from_ptr(d.description);
                    names.insert((d.port, d.device, d.index, d.id), name.to_owned());
                    descriptor = descriptor.add(1);
                }
            }
            *INPUT_NAMES.lock().unwrap() = names;
            true
        }
        ENVIRONMENT_SET_CONTROLLER_INFO => {
            let mut info = data.cast::<ControllerInfo>();
            let mut ports = Vec::new();
            // SAFETY: the core passes an array of `retro_controller_info`
            // ending in a null `types`, each with `num_types` descriptions.
            unsafe {
                while !(*info).types.is_null() {
                    let types =
                        std::slice::from_raw_parts((*info).types, (*info).num_types as usize);
                    ports.push(
                        types
                            .iter()
                            .map(|kind| {
                                let name = std::ffi::CStr::from_ptr(kind.desc);
                                (name.to_string_lossy().into_owned(), kind.id)
                            })
                            .collect(),
                    );
                    info = info.add(1);
                }
            }
            *PORT_TYPES.lock().unwrap() = ports;
            true
        }
        ENVIRONMENT_GET_RUMBLE_INTERFACE => {
            if !*OFFER_RUMBLE.lock().unwrap() {
                return false;
            }
            // SAFETY: the core passes a writable `retro_rumble_interface`, one
            // function pointer.
            unsafe {
                *data.cast::<Option<unsafe extern "C" fn(c_uint, c_uint, u16) -> bool>>() =
                    Some(set_rumble_state);
            }
            true
        }
        ENVIRONMENT_SET_SUBSYSTEM_INFO => {
            let mut info = data.cast::<SubsystemInfo>();
            let text = |pointer| {
                // SAFETY: the core's strings are NUL-terminated and static.
                unsafe { std::ffi::CStr::from_ptr(pointer) }
                    .to_string_lossy()
                    .into_owned()
            };
            let mut declared = Vec::new();
            // SAFETY: the core passes an array of `retro_subsystem_info`
            // ending in a null `desc`, with `num_roms` ROMs each holding
            // `num_memory` memories (null when none), all static.
            unsafe {
                while !(*info).desc.is_null() {
                    let roms = std::slice::from_raw_parts((*info).roms, (*info).num_roms as usize);
                    let roms = roms
                        .iter()
                        .map(|rom| {
                            let memory = if rom.num_memory == 0 {
                                &[]
                            } else {
                                std::slice::from_raw_parts(rom.memory, rom.num_memory as usize)
                            };
                            (
                                text(rom.desc),
                                text(rom.valid_extensions),
                                rom.required,
                                memory
                                    .iter()
                                    .map(|memory| (text(memory.extension), memory.kind))
                                    .collect(),
                            )
                        })
                        .collect();
                    declared.push((text((*info).desc), text((*info).ident), (*info).id, roms));
                    info = info.add(1);
                }
            }
            *SUBSYSTEMS.lock().unwrap() = declared;
            true
        }
        ENVIRONMENT_SET_SYSTEM_AV_INFO => {
            let mut queried = AvInfo::default();
            // SAFETY: the core passes a valid `retro_system_av_info`, and
            // `queried` is writable during the reentrant query.
            let proposed = unsafe {
                retro_get_system_av_info(&mut queried);
                *data.cast::<AvInfo>()
            };
            AV_ANNOUNCEMENTS.lock().unwrap().push((proposed, queried));
            let accepted = *ACCEPT_AV_INFO.lock().unwrap();
            if accepted {
                // SAFETY: the replacement driver has the libretro video signature.
                unsafe { retro_set_video_refresh(Some(restarted_video)) };
            }
            accepted
        }
        ENVIRONMENT_GET_AUDIO_VIDEO_ENABLE => {
            *AUDIO_VIDEO_QUERIES.lock().unwrap() += 1;
            let Some(enabled) = *AUDIO_VIDEO_ENABLE.lock().unwrap() else {
                return false;
            };
            // SAFETY: libretro requires writable `int` storage for this query.
            unsafe { *data.cast::<c_int>() = enabled };
            true
        }
        ENVIRONMENT_GET_SYSTEM_DIRECTORY | ENVIRONMENT_GET_SAVE_DIRECTORY => {
            let directory = if command == ENVIRONMENT_GET_SAVE_DIRECTORY {
                SAVE_DIRECTORY.lock().unwrap()
            } else {
                SYSTEM_DIRECTORY.lock().unwrap()
            };
            let Some(directory) = directory.as_ref() else {
                return false;
            };
            // SAFETY: the core passes writable `const char *` storage; the
            // string lives until the test replaces it.
            unsafe { *data.cast::<*const c_char>() = directory.as_ptr() };
            true
        }
        ENVIRONMENT_SET_DISK_CONTROL_EXT_INTERFACE => {
            // SAFETY: the core passes null or a static, readable interface.
            *DISK_CONTROL.lock().unwrap() = unsafe { data.cast::<DiskControl>().as_ref() }.copied();
            true
        }
        _ => command == ENVIRONMENT_SET_PIXEL_FORMAT,
    }
}

unsafe extern "C" fn video(data: *const c_void, width: c_uint, height: c_uint, pitch: usize) {
    assert!(!data.is_null(), "video callbacks carry pixels");
    assert_eq!(pitch, width as usize * 4);
    // SAFETY: the core passes `height` rows of `pitch` bytes, alive for the call.
    let pixels =
        unsafe { std::slice::from_raw_parts(data.cast::<u32>(), (width * height) as usize) };
    let black = pixels.iter().all(|&pixel| pixel & 0x00ff_ffff == 0);
    let centre = pixels[(height / 2 * width + width / 2) as usize];
    FRAMES.lock().unwrap().push((width, height, black, centre));
}

/// Every stereo frame the core passed, in order.
static AUDIO: Mutex<Vec<[i16; 2]>> = Mutex::new(Vec::new());
/// The frame count of each audio batch the core passed, in order.
static AUDIO_BATCHES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

unsafe extern "C" fn audio(data: *const i16, frames: usize) -> usize {
    // SAFETY: the core passes `frames` interleaved stereo pairs, alive for the call.
    let pcm = unsafe { std::slice::from_raw_parts(data, frames * 2) };
    AUDIO_BATCHES.lock().unwrap().push(frames);
    AUDIO
        .lock()
        .unwrap()
        .extend(pcm.as_chunks::<2>().0.iter().copied());
    frames
}

/// What the core passed on each run so far, `None` for a field of silence.
fn played(core: &Core) -> Vec<Option<Vec<[i16; 2]>>> {
    let av = core.av_info();
    let field = av.sample_rate / av.fps;
    let pcm = AUDIO.lock().unwrap();
    let mut rest = pcm.as_slice();
    let batches = AUDIO_BATCHES.lock().unwrap();
    let runs = batches.iter().map(|&frames| {
        let (run, after) = rest.split_at(frames);
        rest = after;
        let silent = run.iter().all(|frame| *frame == [0, 0]);
        // The run can just have measured another field rate.
        let whole = (frames as f64 - field).abs() <= 1.5;
        assert!(!silent || whole, "{frames} silent frames for {field}");
        (!silent).then(|| run.to_vec())
    });
    runs.collect()
}

static INPUT_POLLS: Mutex<usize> = Mutex::new(0);

unsafe extern "C" fn poll() {
    *INPUT_POLLS.lock().unwrap() += 1;
}

/// The joypad buttons held on each port, as `RETRO_DEVICE_ID_JOYPAD_*` bits.
static HELD: Mutex<[u16; 4]> = Mutex::new([0; 4]);
/// The left stick X and Y values of each RetroPad.
static LEFT_STICKS: Mutex<[[i16; 2]; 4]> = Mutex::new([[0; 2]; 4]);
/// Each port's mouse: X and Y motion since the last poll, then the left and
/// right buttons, indexed by `RETRO_DEVICE_ID_MOUSE_*`.
static MICE: Mutex<[[i16; 4]; 4]> = Mutex::new([[0; 4]; 4]);
/// The ports the core has read.
static READ_PORTS: Mutex<[bool; 4]> = Mutex::new([false; 4]);

unsafe extern "C" fn input(port: c_uint, device: c_uint, index: c_uint, id: c_uint) -> i16 {
    let port = port as usize;
    READ_PORTS.lock().unwrap()[port] = true;
    match (device, index, id) {
        (DEVICE_JOYPAD, 0, id) => i16::from(HELD.lock().unwrap()[port] & 1 << id != 0),
        (DEVICE_MOUSE, 0, id @ 0..4) => MICE.lock().unwrap()[port][id as usize],
        (DEVICE_ANALOG, ANALOG_LEFT, axis @ (ANALOG_X | ANALOG_Y)) => {
            LEFT_STICKS.lock().unwrap()[port][axis as usize]
        }
        _ => 0,
    }
}

/// One loaded content, unloaded and deinitialized on drop.
struct Core {
    _turn: MutexGuard<'static, ()>,
}

impl Core {
    fn load(content: &[u8]) -> Option<Self> {
        Self::load_from(None, content)
    }

    fn load_from(path: Option<&std::ffi::CStr>, content: &[u8]) -> Option<Self> {
        Self::load_configured(path, content, || {})
    }

    /// Load after `configure` sets this frontend up, holding the turn.
    fn load_with(content: &[u8], configure: impl FnOnce()) -> Option<Self> {
        Self::load_configured(None, content, configure)
    }

    fn load_configured(
        path: Option<&std::ffi::CStr>,
        content: &[u8],
        configure: impl FnOnce(),
    ) -> Option<Self> {
        let turn = INSTANCE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Start with idle pads and no option or output override.
        *HELD.lock().unwrap() = [0; 4];
        *LEFT_STICKS.lock().unwrap() = [[0; 2]; 4];
        *PROTECT_OPTION.lock().unwrap() = None;
        *EXPANSION_OPTION.lock().unwrap() = None;
        *STICK_OPTION.lock().unwrap() = None;
        *EEPROM_OPTION.lock().unwrap() = None;
        *VOICE_OPTION.lock().unwrap() = None;
        *MOUSE_OPTION.lock().unwrap() = None;
        *BIO_OPTION.lock().unwrap() = None;
        *DEBUG_OPTION.lock().unwrap() = None;
        *GAMESHARK_OPTION.lock().unwrap() = None;
        *ENGINE_OPTION.lock().unwrap() = None;
        *MICE.lock().unwrap() = [[0; 4]; 4];
        *STATE_CONTEXT.lock().unwrap() = None;
        *AUDIO_VIDEO_ENABLE.lock().unwrap() = None;
        *ACCEPT_AV_INFO.lock().unwrap() = true;
        *MESSAGES.lock().unwrap() = None;
        *AUDIO_VIDEO_QUERIES.lock().unwrap() = 0;
        *INPUT_POLLS.lock().unwrap() = 0;
        configure();
        FRAMES.lock().unwrap().clear();
        AUDIO.lock().unwrap().clear();
        AUDIO_BATCHES.lock().unwrap().clear();
        take_av_announcements();
        *REFUSE_RUMBLE.lock().unwrap() = None;
        RUMBLE.lock().unwrap().clear();
        DECLARED.lock().unwrap().clear();
        PORT_TYPES.lock().unwrap().clear();
        INPUT_NAMES.lock().unwrap().clear();
        *READ_PORTS.lock().unwrap() = [false; 4];
        // SAFETY: the callbacks keep libretro's signatures.
        unsafe {
            retro_set_environment(Some(environment));
            retro_set_video_refresh(Some(video));
            retro_set_audio_sample_batch(Some(audio));
            retro_set_input_poll(Some(poll));
            retro_set_input_state(Some(input));
            retro_init();
        }
        let core = Self { _turn: turn };
        core.load_content(path, content).then_some(core)
    }

    fn load_content(&self, path: Option<&std::ffi::CStr>, content: &[u8]) -> bool {
        let game = GameInfo {
            path: path.map_or(std::ptr::null(), std::ffi::CStr::as_ptr),
            data: content.as_ptr().cast(),
            size: content.len(),
            meta: std::ptr::null(),
        };
        // SAFETY: the core is initialized; `game` and its data outlive the call.
        unsafe { retro_load_game(&game) }
    }

    fn av_info(&self) -> AvInfo {
        let mut info = AvInfo::default();
        // SAFETY: this test holds the core's turn, and `info` is writable.
        unsafe { retro_get_system_av_info(&mut info) };
        info
    }

    fn run(&self, times: usize) {
        for _ in 0..times {
            // SAFETY: content is loaded.
            unsafe { retro_run() };
        }
    }

    fn reset(&self) {
        // SAFETY: content is loaded.
        unsafe { retro_reset() };
    }

    /// The save memory, as a frontend reads it to write its save file and
    /// writes the loaded file into it.
    fn save_ram(&mut self) -> &mut [u8] {
        // SAFETY: the core keeps this memory, of this size, until unload; the
        // tests do not hold it across another entry point.
        unsafe {
            let size = retro_get_memory_size(MEMORY_SAVE_RAM);
            let data = retro_get_memory_data(MEMORY_SAVE_RAM);
            if size == 0 {
                assert!(data.is_null());
                return &mut [];
            }
            assert!(!data.is_null());
            std::slice::from_raw_parts_mut(data.cast::<u8>(), size)
        }
    }

    /// The first SRAM word as the guest reads it: the file stores it as a
    /// little-endian host word.
    fn first_word(&mut self) -> u32 {
        u32::from_le_bytes(self.save_ram()[SRAM][..4].try_into().unwrap())
    }

    /// Store the first SRAM word as Mupen64Plus-Next's file holds it.
    fn set_first_word(&mut self, value: u32) {
        self.save_ram()[SRAM][..4].copy_from_slice(&value.to_le_bytes());
    }

    /// The cartridge clock's file memory, empty without a clock, as a
    /// frontend reads it to write `<content>.rtc` and loads that file.
    fn clock_memory(&mut self) -> &mut [u8] {
        // SAFETY: as for `save_ram`.
        unsafe {
            let size = retro_get_memory_size(MEMORY_RTC);
            let data = retro_get_memory_data(MEMORY_RTC);
            if size == 0 {
                assert!(data.is_null());
                return &mut [];
            }
            assert!(!data.is_null());
            std::slice::from_raw_parts_mut(data.cast::<u8>(), size)
        }
    }

    fn address(&self) -> usize {
        // SAFETY: content is loaded.
        unsafe { retro_get_memory_data(MEMORY_SAVE_RAM) as usize }
    }

    /// RDRAM as a frontend tool such as rcheevos reads it.
    fn system_ram(&mut self) -> &mut [u8] {
        // SAFETY: as for `save_ram`.
        unsafe {
            let size = retro_get_memory_size(MEMORY_SYSTEM_RAM);
            let data = retro_get_memory_data(MEMORY_SYSTEM_RAM);
            assert!(!data.is_null());
            std::slice::from_raw_parts_mut(data.cast::<u8>(), size)
        }
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        // SAFETY: as in `load`.
        unsafe {
            retro_unload_game();
            retro_deinit();
        }
    }
}

#[test]
fn a_save_the_frontend_loads_is_the_one_the_guest_reads() {
    let mut core = Core::load(&counter()).unwrap();
    let address = core.address();
    let save = core.save_ram();
    assert_eq!(save.len(), SAVE_MEMORY_BYTES);
    assert!(
        fresh_except(save, 0..0),
        "four formatted empty cards and erased cartridge saves before a file loads"
    );
    // The frontend loads its save file between load and the first run: a
    // file another core wrote, with Controller Pak and EEPROM bytes this
    // cartridge does not use.
    save.fill(0x5a);
    core.set_first_word(5);
    core.run(RUNS);
    assert_eq!(core.first_word(), 6);
    let save = core.save_ram();
    assert!(save[..SRAM.start].iter().all(|&byte| byte == 0x5a));
    assert!(save[SRAM.start + 4..].iter().all(|&byte| byte == 0x5a));
    // A console reset keeps the cartridge's save: the guest counts again.
    core.reset();
    core.run(RUNS);
    assert_eq!(core.first_word(), 7);
    // The frontend keeps the address it was given.
    assert_eq!(core.address(), address);
}

/// The guest's word at RDRAM `address`, from system RAM in
/// Mupen64Plus-Next's layout: whole words in host byte order.
fn system_word(memory: &[u8], address: usize) -> u32 {
    u32::from_ne_bytes(memory[address..][..4].try_into().unwrap())
}

#[test]
fn system_ram_shows_rdram_in_mupen64plus_layout() {
    let rom = expansion_probe();
    for (expansion, upper) in [(c"enabled", 0x2468_ace0), (c"disabled", 0)] {
        let mut core =
            Core::load_with(&rom, || *EXPANSION_OPTION.lock().unwrap() = Some(expansion)).unwrap();
        // As rcheevos does, ask once at load, before the first run.
        let address = core.system_ram().as_ptr();
        core.run(RUNS);
        let boots = core.first_word();
        let memory = core.system_ram();
        assert_eq!(memory.as_ptr(), address);
        // Always 8 MiB, the base console's upper half reading as zero.
        assert_eq!(memory.len(), 8 << 20);
        assert_eq!(system_word(memory, BUFFER as usize), boots);
        assert_eq!(system_word(memory, 0x30_0000), 0x1357_9bdf);
        assert_eq!(system_word(memory, 0x70_0000), upper);
        // Byte by byte, the guest's big-endian word sits at `a ^ 3` on a
        // little-endian host.
        #[cfg(target_endian = "little")]
        assert_eq!(memory[0x30_0000..][..4], [0xdf, 0x9b, 0x57, 0x13]);
        if expansion == c"disabled" {
            assert!(memory[0x40_0000..].iter().all(|&byte| byte == 0));
        }
    }
}

#[test]
fn system_ram_follows_runs_resets_and_restores_at_one_address() {
    let rom = expansion_probe();
    let mut core = Core::load_with(&rom, || {
        *EXPANSION_OPTION.lock().unwrap() = Some(c"enabled");
        // The restore takes the boot count in SRAM back.
        allow_rollback();
    })
    .unwrap();
    // The core copies nothing until the frontend first asks; that request
    // shows the machine as it is now.
    core.run(RUNS);
    let boots = core.first_word();
    let address = core.system_ram().as_ptr();
    assert_eq!(system_word(core.system_ram(), BUFFER as usize), boots);
    assert_eq!(system_word(core.system_ram(), 0x30_0000), 0x1357_9bdf);
    let state = serialize();
    // A frontend write lasts only until the core next copies RDRAM.
    // The reset boots the console again, before the guest stores there.
    core.system_ram()[0x30_0000..][..4].fill(0xff);
    core.reset();
    assert_eq!(system_word(core.system_ram(), 0x30_0000), 0);
    core.run(RUNS);
    assert_eq!(system_word(core.system_ram(), BUFFER as usize), boots + 1);
    // A restore shows the restored machine before the next run.
    assert!(unserialize(&state));
    assert_eq!(system_word(core.system_ram(), BUFFER as usize), boots);
    assert_eq!(core.system_ram().as_ptr(), address);
}

#[test]
fn expansion_pak_is_selected_at_load_and_kept_at_reset() {
    let rom = expansion_probe();
    let mut file: Vec<u8> = (0..SAVE_MEMORY_BYTES).map(|i| (i % 251) as u8).collect();
    file[SRAM.start..][..4].copy_from_slice(&17u32.to_le_bytes());
    let check_boot = |core: &mut Core, boots: u32, ram: u32, upper: u32| {
        core.run(RUNS);
        let save = core.save_ram();
        let expected: Vec<_> = [boots, ram, 0x1357_9bdf, upper]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        assert_eq!(&save[SRAM.start..][..16], expected.as_slice());
        assert_eq!(&save[..SRAM.start], &file[..SRAM.start]);
        assert_eq!(&save[SRAM.start + 16..], &file[SRAM.start + 16..]);
    };

    let mut core = Core::load_with(&rom, || {
        *EXPANSION_OPTION.lock().unwrap() = Some(c"disabled")
    })
    .unwrap();
    core.save_ram().copy_from_slice(&file);
    // Changing the option after load cannot affect the first run, which
    // boots with the frontend's save, or a subsequent reset.
    *EXPANSION_OPTION.lock().unwrap() = Some(c"enabled");
    let address = core.address();
    check_boot(&mut core, 18, 0x0040_0000, 0);
    core.reset();
    check_boot(&mut core, 19, 0x0040_0000, 0);
    assert_eq!(core.address(), address);
    drop(core);

    let mut core = Core::load_with(&rom, || {
        *EXPANSION_OPTION.lock().unwrap() = Some(c"enabled")
    })
    .unwrap();
    core.save_ram().copy_from_slice(&file);
    let address = core.address();
    check_boot(&mut core, 18, 0x0080_0000, 0x2468_ace0);
    *EXPANSION_OPTION.lock().unwrap() = Some(c"disabled");
    core.reset();
    check_boot(&mut core, 19, 0x0080_0000, 0x2468_ace0);
    assert_eq!(core.address(), address);
    drop(core);

    // Missing and unknown values select Auto, which installs the Pak for an
    // unspecified declaration. Disabled is the control.
    for (value, expanded) in [
        (Some(c"disabled"), false),
        (Some(c"unknown"), true),
        (None, true),
    ] {
        let mut core = Core::load_with(&rom, || *EXPANSION_OPTION.lock().unwrap() = value).unwrap();
        core.save_ram().copy_from_slice(&file);
        if expanded {
            check_boot(&mut core, 18, 0x0080_0000, 0x2468_ace0);
        } else {
            check_boot(&mut core, 18, 0x0040_0000, 0);
        }
    }

    // Only a declared unused Pak keeps the base console under Auto. Preserve
    // both save and low flag bits.
    for (flags, order, value, expanded) in [
        (0x30, 1, Some(c"auto"), true),
        (0x30, 2, Some(c"disabled"), false),
        (0x34, 1, Some(c"auto"), false),
        (0x34, 4, None, false),
        (0x37, 1, Some(c"unknown"), false),
        (0x34, 1, Some(c"enabled"), true),
        (0x38, 2, Some(c"auto"), true),
        (0x38, 1, Some(c"disabled"), false),
        (0x3c, 4, None, true),
        (0x3f, 1, Some(c"unknown"), true),
        (0x3c, 1, Some(c"disabled"), false),
        (0x3c, 1, Some(c"auto"), true),
    ] {
        let mut image = rom.clone();
        image[0x3f] = flags;
        for unit in image.chunks_exact_mut(order) {
            unit.reverse();
        }
        let mut core = Core::load_with(&image, || {
            *EXPANSION_OPTION.lock().unwrap() = value;
            *MESSAGES.lock().unwrap() = Some(MessageFrontend {
                accepts_legacy: true,
                ..MessageFrontend::default()
            });
        })
        .unwrap();
        core.save_ram().copy_from_slice(&file);
        if expanded {
            check_boot(&mut core, 18, 0x0080_0000, 0x2468_ace0);
        } else {
            check_boot(&mut core, 18, 0x0040_0000, 0);
        }
        let messages = MESSAGES.lock().unwrap();
        let notices = &messages.as_ref().unwrap().notifications;
        if flags == 0x3c && !expanded {
            assert_eq!(notices.len(), 1);
            assert!(notices[0].text.contains("Expansion Pak") && notices[0].text.contains("Auto"));
        } else {
            assert!(notices.is_empty());
        }
    }
    // Retail headers carry no declaration, so even an "unused" nibble pattern
    // there leaves Auto installing the Pak.
    let mut retail = rom;
    retail[0x3b..0x40].copy_from_slice(b"NZLE\x34");
    let mut core = Core::load(&retail).unwrap();
    core.save_ram().copy_from_slice(&file);
    check_boot(&mut core, 18, 0x0080_0000, 0x2468_ace0);
}

#[test]
fn expansion_conflict_keeps_the_large_save_warning_visible() {
    let mut image = declaring(4);
    image[0x3f] = 0x4c;
    let _core = Core::load_with(&image, || {
        *EXPANSION_OPTION.lock().unwrap() = Some(c"disabled");
        *MESSAGES.lock().unwrap() = Some(MessageFrontend {
            version: Some(1),
            accepts_extended: true,
            ..MessageFrontend::default()
        });
    })
    .unwrap();
    let messages = MESSAGES.lock().unwrap();
    let notices = &messages.as_ref().unwrap().notifications;
    assert_eq!(notices.len(), 1);
    assert!(notices[0].text.contains("separate save folders"));
    assert!(notices[0].text.contains("Expansion Pak required"));
}

#[test]
fn without_a_save_file_the_guest_starts_from_erased_sram() {
    let mut core = Core::load(&counter()).unwrap();
    core.run(RUNS);
    // 0xffff_ffff + 1 wraps to zero; the rest stays erased.
    assert_eq!(core.first_word(), 0);
    assert!(fresh_except(core.save_ram(), SRAM.start..SRAM.start + 4));
    // Reset before ever running applies a loaded save too.
    drop(core);
    let mut core = Core::load(&counter()).unwrap();
    core.set_first_word(41);
    core.reset();
    core.run(RUNS);
    assert_eq!(core.first_word(), 42);
}

#[test]
fn byte_swapped_dumps_load_as_the_same_cartridge() {
    let image = counter();
    let v64: Vec<u8> = image
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|&[high, low]| [low, high])
        .collect();
    let n64: Vec<u8> = image
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[a, b, c, d]| [d, c, b, a])
        .collect();
    // A state names the canonical image, so it restores under any dump.
    // Each dump's run reaches the same save word, so save protection agrees.
    let state = {
        let mut core = Core::load(&image).unwrap();
        core.set_first_word(9);
        core.run(RUNS);
        serialize()
    };
    for dump in [v64, n64] {
        let mut core = Core::load(&dump).unwrap();
        core.set_first_word(9);
        core.run(RUNS);
        assert_eq!(core.first_word(), 10);
        assert!(unserialize(&state));
        assert!(serialize() == state);
    }
}

#[test]
fn an_image_without_a_save_board_still_keeps_the_controller_pak() {
    let mut core = Core::load(&build(Parts {
        count: false,
        fill: false,
        pak: false,
        rumble: false,
        ports: false,
        audio: false,
        replay: false,
    }))
    .unwrap();
    assert_eq!(core.save_ram().len(), SAVE_MEMORY_BYTES);
    assert!(fresh_except(core.save_ram(), 0..0));
    core.run(RUNS);
    assert!(fresh_except(core.save_ram(), 0..0));
}

/// The Pak guest, on an image that declares no save board.
fn pak_counter() -> Vec<u8> {
    build(Parts {
        count: false,
        fill: false,
        pak: true,
        rumble: false,
        ports: false,
        audio: false,
        replay: false,
    })
}

/// Report the first allocation table's checksum byte plus one in the last
/// block. A formatted empty card and a zero-filled card differ at 0x0101.
fn pak_allocation_probe() -> Vec<u8> {
    let mut code = count_pak(0, 1);
    code.extend([0x1000_ffff, 0]); // idle
    code.resize(((PAK_FRAMES - 0x400) / 4) as usize, 0);
    code.extend(pak_counter_frames(0, 0x0100));
    code.resize(((PIF_REPLY + 0x40 - 0x400) / 4) as usize, 0);
    compatibility_rom(code, false)
}

#[test]
fn the_guest_reads_new_and_frontend_supplied_pak_metadata_at_cold_boot() {
    let rom = pak_allocation_probe();
    for reset in [false, true] {
        for (case, checksum) in [
            ("new", None),
            ("zero-filled", Some(0)),
            ("damaged", Some(0xa7)),
        ] {
            let mut core = Core::load(&rom).unwrap();
            let mut expected = core.save_ram().to_vec();
            assert!(fresh_except(&expected, 0..0));
            if let Some(byte) = checksum {
                if byte == 0 {
                    expected.fill(0);
                }
                expected[PAK.start + 0x0101] = byte;
                core.save_ram().copy_from_slice(&expected);
            }
            if reset {
                core.reset();
                assert!(
                    core.save_ram() == expected,
                    "{case}: bytes changed at reset"
                );
            }
            core.run(RUNS);

            // The damaged card has mismatched allocation tables. The guest
            // still reads its supplied checksum, then changes only one byte.
            let report = checksum.unwrap_or(0x71) + 1;
            let save = core.save_ram();
            assert_eq!(save[PAK_COUNTER], report, "{case}, reset {reset}");
            expected[PAK_COUNTER] = report;
            assert!(
                save == expected,
                "{case}, reset {reset}: other bytes changed"
            );
        }
    }
}

#[test]
fn the_controller_pak_lives_in_the_first_pak_region() {
    // Nothing loaded: the guest counts in the new card's last data block.
    let mut core = Core::load(&pak_counter()).unwrap();
    core.run(RUNS);
    assert_eq!(core.save_ram()[PAK_COUNTER], 1);
    assert!(fresh_except(core.save_ram(), PAK_COUNTER..PAK_COUNTER + 1));
    // A console reset keeps the Pak.
    core.reset();
    core.run(RUNS);
    assert_eq!(core.save_ram()[PAK_COUNTER], 2);
    assert!(fresh_except(core.save_ram(), PAK_COUNTER..PAK_COUNTER + 1));
    drop(core);

    // A file another core wrote: its Pak 1 is the one the guest reads, and
    // the other regions are kept as loaded.
    let mut core = Core::load(&pak_counter()).unwrap();
    let file: Vec<u8> = (0..SAVE_MEMORY_BYTES).map(|i| (i % 251) as u8).collect();
    core.save_ram().copy_from_slice(&file);
    core.save_ram()[PAK_COUNTER] = 41;
    core.run(RUNS);
    let save = core.save_ram();
    assert_eq!(save[PAK_COUNTER], 42);
    // The guest wrote the rest of that block as zeros.
    assert!(save[PAK_COUNTER + 1..PAK.end].iter().all(|&byte| byte == 0));
    assert_eq!(save[..PAK_COUNTER], file[..PAK_COUNTER]);
    assert_eq!(save[PAK.end..], file[PAK.end..]);
    drop(core);

    // A reset before the first run applies a loaded Pak too.
    let mut core = Core::load(&pak_counter()).unwrap();
    core.save_ram()[PAK_COUNTER] = 7;
    core.reset();
    core.run(RUNS);
    assert_eq!(core.save_ram()[PAK_COUNTER], 8);
}

/// An idle guest whose header declares libdragon save type `code`.
fn declaring(code: u8) -> Vec<u8> {
    let mut image = build(Parts {
        count: false,
        fill: false,
        pak: false,
        rumble: false,
        ports: false,
        audio: false,
        replay: false,
    });
    image[0x3c..0x40].copy_from_slice(&[b'E', b'D', b'E', code << 4]);
    image
}

#[test]
fn each_board_gets_its_save_memory_size_and_keeps_a_loaded_file() {
    // libdragon header save types: 1 EEPROM 4 Kbit, 2 EEPROM 16 Kbit,
    // 3 SRAM 256 Kbit, 5 FlashRAM 1 Mbit; 4 banked 768 Kbit and 6 linear
    // 1 Mbit SRAM have no place in Mupen64Plus-Next's layout and follow it.
    for (code, size) in [
        (1, SAVE_MEMORY_BYTES),
        (2, SAVE_MEMORY_BYTES),
        (3, SAVE_MEMORY_BYTES),
        (5, SAVE_MEMORY_BYTES),
        (4, SAVE_MEMORY_BYTES + 96 * 1024),
        (6, SAVE_MEMORY_BYTES + 128 * 1024),
    ] {
        let mut core = Core::load(&declaring(code)).unwrap();
        let save = core.save_ram();
        assert_eq!(save.len(), size, "save type {code}");
        assert!(fresh_except(save, 0..0), "save type {code}");
        // A loaded file round-trips through boot and every run unchanged.
        let file: Vec<u8> = (0..size).map(|i| (i % 253) as u8).collect();
        core.save_ram().copy_from_slice(&file);
        core.run(RUNS);
        assert_eq!(core.save_ram(), file.as_slice(), "save type {code}");
    }
}

const EEPROM_BLOCK: [u8; 8] = [0x71, 0x25, 0x39, 0xe8, 0xb0, 0xc2, 0x7a, 0xd1];

/// Program block 0, exchange a second packet within the 6 ms programming
/// window, then idle so a withheld notification cannot come from a new retry.
fn eeprom_programmer(during_write: &[u8]) -> Vec<u8> {
    const REQUEST: u32 = 0xe00;
    let mut code = pif_exchange(REQUEST);
    code.extend(pif_exchange(REQUEST + 0x40));
    configure_ntsc_vi(&mut code);
    code.extend([0x1000_ffff, 0]);
    code.resize(((REQUEST - 0x400) / 4) as usize, 0);
    let mut write = [10, 1, 5, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    write[4..].copy_from_slice(&EEPROM_BLOCK);
    code.extend(pif_frame(4, &write, 1));
    code.extend(pif_frame(4, during_write, usize::from(during_write[1])));
    let mut rom = compatibility_rom(code, false);
    rom[0x3c..0x40].copy_from_slice(b"EDE\x10"); // 4 Kbit EEPROM
    rom
}

#[test]
fn homebrew_eeprom_buffering_is_a_load_choice_and_preserves_inactive_save_bytes() {
    // The second command addresses the final block on both capacities.
    let mut rom = eeprom_programmer(&[10, 1, 5, 0xff, 1, 2, 3, 4, 5, 6, 7, 8]);
    let seed: Vec<_> = (0..SAVE_MEMORY_BYTES).map(|i| (i % 251) as u8).collect();
    for (header, last) in [
        (*b"NEDE\x10", Some(512 - 8)),
        (*b"NEDE\x20", Some(2048 - 8)),
        (*b"NSME\x00", None), // retail EEPROM hint
    ] {
        rom[0x3b..0x40].copy_from_slice(&header);
        let mut expected = seed.clone();
        expected[..8].copy_from_slice(&EEPROM_BLOCK);
        let mut core = Core::load_with(&rom, || {
            *EEPROM_OPTION.lock().unwrap() = Some(c"buffered");
        })
        .unwrap();
        let address = core.address();
        core.save_ram().copy_from_slice(&seed);
        // Even a change before the first run requires a content reload.
        *EEPROM_OPTION.lock().unwrap() = Some(c"timed");
        *OPTION_UPDATE.lock().unwrap() = Some(true);
        if let Some(offset) = last {
            expected[offset..offset + 8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        }
        core.run(RUNS);
        assert!(core.save_ram() == expected, "{header:?}");
        let state = serialize();
        core.reset();
        assert!(unserialize(&state));
        core.run(1);
        assert_eq!(core.address(), address);
        assert!(core.save_ram() == expected);
    }
}

#[test]
fn replacing_the_environment_supersedes_unfinished_registrations() {
    static CALLS: Mutex<Vec<(&str, c_uint)>> = Mutex::new(Vec::new());

    unsafe extern "C" fn first(command: c_uint, _: *mut c_void) -> bool {
        CALLS.lock().unwrap().push(("first", command));
        if command == ENVIRONMENT_SET_VARIABLES {
            // SAFETY: the new callback has the same ABI and can re-enter.
            unsafe { retro_set_environment(Some(second)) };
        }
        true
    }
    unsafe extern "C" fn second(command: c_uint, _: *mut c_void) -> bool {
        CALLS.lock().unwrap().push(("second", command));
        if command == ENVIRONMENT_SET_CONTROLLER_INFO {
            // SAFETY: withdraw this callback before the last registration.
            unsafe { retro_set_environment(None) };
        }
        true
    }

    let _turn = INSTANCE.lock().unwrap_or_else(|err| err.into_inner());
    // SAFETY: this test owns the instance. Both callbacks have static lifetime.
    unsafe { retro_set_environment(Some(first)) };
    let calls = std::mem::take(&mut *CALLS.lock().unwrap());
    assert_eq!(
        calls,
        [
            ("first", ENVIRONMENT_SET_VARIABLES),
            ("second", ENVIRONMENT_SET_VARIABLES),
            ("second", ENVIRONMENT_SET_CONTROLLER_INFO),
        ]
    );
}

#[test]
fn load_uses_the_replacement_environment_for_eeprom_and_save_protection() {
    // Only the second callback supplies buffering. Only the final one
    // supplies the save policy. Neither option can come from a retired callback.
    unsafe extern "C" fn first(command: c_uint, data: *mut c_void) -> bool {
        if command == ENVIRONMENT_GET_VARIABLE {
            // SAFETY: the core passes a variable with a NUL-terminated key.
            let key = unsafe { std::ffi::CStr::from_ptr((*data.cast::<Variable>()).key) };
            if key == c"pinch64_expansion_pak" {
                // SAFETY: the frontend may replace its callback reentrantly.
                unsafe { retro_set_environment(Some(second)) };
            } else if key == c"pinch64_homebrew_eeprom" || key == c"pinch64_protect_saves" {
                return false;
            }
        }
        // SAFETY: forward the core's original command and data unchanged.
        unsafe { environment(command, data) }
    }

    unsafe extern "C" fn second(command: c_uint, data: *mut c_void) -> bool {
        if command == ENVIRONMENT_GET_VARIABLE {
            // SAFETY: the core passes a writable variable with a NUL-terminated key.
            let variable = unsafe { &mut *data.cast::<Variable>() };
            // SAFETY: as above.
            let key = unsafe { std::ffi::CStr::from_ptr(variable.key) };
            if key == c"pinch64_homebrew_eeprom" {
                // SAFETY: the frontend may replace its callback reentrantly.
                unsafe { retro_set_environment(Some(environment)) };
                variable.value = c"buffered".as_ptr();
                return true;
            }
            if key == c"pinch64_protect_saves" {
                return false;
            }
        }
        // SAFETY: forward the core's original command and data unchanged.
        unsafe { environment(command, data) }
    }

    let rom = eeprom_programmer(&[10, 1, 5, 1, 1, 2, 3, 4, 5, 6, 7, 8]);
    for (policy, accepted) in [(c"enabled", false), (c"allow rollback", true)] {
        let mut core = Core::load(&rom).unwrap();
        // SAFETY: still holding the initialized core's turn between loads.
        unsafe {
            retro_unload_game();
            retro_set_environment(Some(first));
        }
        *PROTECT_OPTION.lock().unwrap() = Some(policy);
        assert!(core.load_content(None, &rom));
        core.save_ram()[..16].fill(0x5a);
        let before = serialize();
        core.run(RUNS);
        assert_eq!(core.save_ram()[..8], EEPROM_BLOCK);
        assert_eq!(core.save_ram()[8..16], [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(unserialize(&before), accepted, "{policy:?}");
        assert!(unserialize(&serialize()), "matching progress can resume");
    }
}

#[test]
fn a_different_eeprom_mode_refuses_state_before_the_frontend_finishes_loading() {
    let rom = eeprom_programmer(&[10, 1, 5, 1, 1, 2, 3, 4, 5, 6, 7, 8]);
    let load = |value| Core::load_with(&rom, || *EEPROM_OPTION.lock().unwrap() = value).unwrap();
    let core = load(Some(c"buffered"));
    let buffered = serialize();
    drop(core);
    for value in [None, Some(c"timed"), Some(c"unknown")] {
        let mut core = load(value);
        let timed = serialize();
        assert!(!unserialize(&buffered), "{value:?}");
        assert!(serialize() == timed);
        core.save_ram()[..16].fill(0x5a);
        *EEPROM_OPTION.lock().unwrap() = Some(c"buffered");
        core.reset();
        core.run(RUNS);
        assert_eq!(core.save_ram()[..8], EEPROM_BLOCK);
        assert_eq!(core.save_ram()[8..16], [0x5a; 8]);
        drop(core);
        let _core = load(Some(c"buffered"));
        assert!(!unserialize(&timed));
    }
}

#[test]
fn busy_eeprom_access_warns_once_per_content_on_visible_play() {
    for (case, packet, warns, defer) in [
        ("write with Identify poll", &[1, 3, 0][..], false, false),
        ("read while busy", &[2, 8, 4, 1][..], true, true),
        (
            "write while busy",
            &[10, 1, 5, 1, 1, 2, 3, 4, 5, 6, 7, 8][..],
            true,
            false,
        ),
    ] {
        let mut core = Core::load_with(&eeprom_programmer(packet), || {
            *MESSAGES.lock().unwrap() = Some(MessageFrontend {
                restart_video_on_message: defer,
                version: Some(1),
                accepts_extended: true,
                ..MessageFrontend::default()
            });
            // Only the message callback should replace the video driver.
            *ACCEPT_AV_INFO.lock().unwrap() = false;
            let outputs = if defer { AV_AUDIO } else { AV_AUDIO | AV_VIDEO };
            *AUDIO_VIDEO_ENABLE.lock().unwrap() = Some(outputs);
        })
        .unwrap();
        let take_notices = || {
            let mut messages = MESSAGES.lock().unwrap();
            std::mem::take(&mut messages.as_mut().unwrap().notifications)
        };
        assert!(take_notices().is_empty(), "{case} at load");
        core.save_ram()[..16].fill(0x5a);
        core.run(RUNS);
        assert_eq!(core.save_ram()[..8], EEPROM_BLOCK, "{case}");
        assert_eq!(core.save_ram()[8..16], [0x5a; 8], "{case}");

        if defer {
            assert!(take_notices().is_empty(), "{case} without video");
            assert!(FRAMES.lock().unwrap().is_empty());
            *AUDIO_VIDEO_ENABLE.lock().unwrap() = Some(AV_AUDIO | AV_VIDEO);
            // The callback installed by the notice must get this very frame.
            *RESTARTED_FRAMES.lock().unwrap() = 0;
            core.run(1);
            assert_eq!(*RESTARTED_FRAMES.lock().unwrap(), 1);
        } else {
            assert_eq!(FRAMES.lock().unwrap().len(), RUNS);
        }
        let notices = take_notices();
        assert_eq!(notices.len(), usize::from(warns), "{case}");
        for notice in notices {
            assert!(
                notice.text.contains("EEPROM") && notice.text.contains("busy"),
                "{case}: {}",
                notice.text
            );
            assert_eq!(notice.details.map(|(level, _, _)| level), Some(2)); // RETRO_LOG_WARN
        }

        // The guest repeats its exchanges after reset, within the same load.
        core.reset();
        core.run(RUNS);
        assert!(take_notices().is_empty(), "{case} after reset");
    }
}

#[test]
fn restoring_an_idle_guest_discards_unseen_busy_accesses() {
    let rom = eeprom_programmer(&[2, 8, 4, 1]);
    let core = Core::load_with(&rom, || {
        *MESSAGES.lock().unwrap() = Some(MessageFrontend {
            version: Some(1),
            accepts_extended: true,
            ..MessageFrontend::default()
        });
        *AUDIO_VIDEO_ENABLE.lock().unwrap() = Some(AV_AUDIO);
    })
    .unwrap();
    core.run(RUNS);
    let idle = serialize();
    core.reset();
    core.run(RUNS);
    assert!(unserialize(&idle));
    *AUDIO_VIDEO_ENABLE.lock().unwrap() = Some(AV_AUDIO | AV_VIDEO);
    core.run(RUNS);
    let count = || {
        MESSAGES
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .notifications
            .len()
    };
    assert_eq!(count(), 0);
    // A fresh boot can still report a new rejection after the restore.
    core.reset();
    core.run(RUNS);
    assert_eq!(count(), 1);
}

#[test]
fn extended_sram_warns_once_when_loaded() {
    let query = ENVIRONMENT_GET_MESSAGE_INTERFACE_VERSION;
    let extended = ENVIRONMENT_SET_MESSAGE_EXT;
    let legacy = ENVIRONMENT_SET_MESSAGE;
    let ordinary = [0, 1, 2, 3, 5].map(|code| (code, Some(1), true, true, &[][..]));
    let extended_boards = [
        (4, Some(1), true, true, &[query, extended][..]),
        (6, Some(2), true, true, &[query, extended][..]),
        (4, None, false, true, &[query, legacy][..]),
        (6, Some(0), false, true, &[query, legacy][..]),
        (6, Some(1), false, true, &[query, extended, legacy][..]),
        (4, Some(1), false, false, &[query, extended, legacy][..]),
    ];
    for (code, version, accepts_extended, accepts_legacy, commands) in
        ordinary.into_iter().chain(extended_boards)
    {
        let core = Core::load_with(&declaring(code), || {
            *MESSAGES.lock().unwrap() = Some(MessageFrontend {
                version,
                accepts_extended,
                accepts_legacy,
                ..MessageFrontend::default()
            });
        })
        .unwrap();
        {
            let messages = MESSAGES.lock().unwrap();
            let messages = messages.as_ref().unwrap();
            assert_eq!(messages.commands, commands, "save type {code}");
            let expected = commands.get(1..).unwrap_or_default();
            assert_eq!(messages.notifications.len(), expected.len());
            for (&command, notification) in expected.iter().zip(&messages.notifications) {
                assert!(
                    notification.text.contains("SRAM") && notification.text.contains("separate"),
                    "{}",
                    notification.text
                );
                let size = SAVE_MEMORY_BYTES + if code == 4 { 96 * 1024 } else { 128 * 1024 };
                assert_eq!(notification.save_size, size);
                if command == extended {
                    assert_eq!(notification.duration, 8000);
                    // RETRO_LOG_WARN, RETRO_MESSAGE_TARGET_ALL, RETRO_MESSAGE_TYPE_NOTIFICATION.
                    assert_eq!(notification.details, Some((2, 0, 0)));
                } else {
                    assert_eq!(notification.duration, 480);
                }
            }
        }
        core.run(1);
        core.reset();
        core.run(1);
        assert_eq!(
            MESSAGES.lock().unwrap().as_ref().unwrap().commands,
            commands
        );
    }
}

#[test]
fn large_sram_follows_the_shared_layout_and_keeps_it() {
    // Banked 768 Kbit (4) and linear 1 Mbit (6) SRAM: the board starts at
    // the end of Mupen64Plus-Next's layout, in cartridge byte order.
    for code in [4u8, 6] {
        let mut image = counter();
        image[0x3f] = code << 4;
        let mut core = Core::load(&image).unwrap();
        let save = core.save_ram();
        save.fill(0x5a);
        save[SAVE_MEMORY_BYTES..][..4].copy_from_slice(&5u32.to_be_bytes());
        core.run(RUNS);
        let save = core.save_ram();
        assert_eq!(save[SAVE_MEMORY_BYTES..][..4], 6u32.to_be_bytes());
        assert!(save[..SAVE_MEMORY_BYTES].iter().all(|&byte| byte == 0x5a));
        assert!(
            save[SAVE_MEMORY_BYTES + 4..]
                .iter()
                .all(|&byte| byte == 0x5a)
        );
    }
}

#[test]
fn a_damaged_cartridge_is_refused() {
    let mut image = counter();
    image[0x40] ^= 1; // IPL3 no longer matches its checksum.
    assert!(Core::load(&image).is_none());
    // A dump's extension makes it a cartridge even with an unknown first
    // word, so it is refused rather than run as a diagnostic program.
    assert!(Core::load_from(Some(c"/roms/game.z64"), &[0x80, 0x37]).is_none());
    let mut unknown = counter();
    unknown[0] = 0;
    assert!(Core::load_from(Some(c"/roms/game.Z64"), &unknown).is_none());
    assert!(Core::load_from(Some(c"/roms/game.z64"), &counter()).is_some());
}

/// The interrupted-erase fixture from `frontend/qt/tests/workflow.cpp` at `99d88dce`,
/// optionally skipping the erase so the same access halts with idle FlashRAM.
fn flash_halt(start_erase: bool) -> Vec<u8> {
    let mut code = Vec::new();
    if start_erase {
        code.push(0x3c08_a801); // lui t0, FlashRAM command register
        code.extend(store(0, 0x4b00_0000)); // select sector 0
        code.extend(store(0, 0x7800_0000)); // start erase
    }
    code.extend([
        0x3c08_a490, // lui t0, unmapped RCP address
        0x8d0a_0000, // lw t2, 0(t0)
    ]);
    let mut rom = compatibility_rom(code, false);
    rom[0x3c..0x40].copy_from_slice(b"EDE\x50"); // Matsushita FlashRAM
    rom
}

#[test]
fn reset_warns_only_when_it_interrupts_a_running_flash_erase() {
    // Replace the environment on reset's last Pak query. Only the new
    // callback accepts messages, including the reentrant save-size query.
    unsafe extern "C" fn replace_on_last_pak(command: c_uint, data: *mut c_void) -> bool {
        if matches!(
            command,
            ENVIRONMENT_SET_MESSAGE | ENVIRONMENT_SET_MESSAGE_EXT
        ) {
            return false;
        }
        if command == ENVIRONMENT_GET_VARIABLE {
            // SAFETY: the core passes a variable with a NUL-terminated key.
            let key = unsafe { std::ffi::CStr::from_ptr((*data.cast::<Variable>()).key) };
            if key == c"pinch64_pak4" {
                // SAFETY: the frontend may replace its callback reentrantly.
                unsafe { retro_set_environment(Some(environment)) };
            }
        }
        // SAFETY: forward the core's original command and data unchanged.
        unsafe { environment(command, data) }
    }

    let mut code = vec![0x3c08_a801]; // FlashRAM command register
    code.extend(store(0, 0x4b00_0000)); // sector 0
    code.extend(store(0, 0x7800_0000)); // erase
    code.extend([0x1000_ffff, 0]); // stay running
    let mut rom = compatibility_rom(code, false);
    rom[0x3c..0x40].copy_from_slice(b"EDE\x50");
    for (version, details) in [(Some(1), Some((2, 0, 0))), (None, None)] {
        let mut core = Core::load_with(&rom, || {
            *MESSAGES.lock().unwrap() = Some(MessageFrontend {
                version,
                accepts_extended: true,
                accepts_legacy: true,
                ..MessageFrontend::default()
            });
        })
        .unwrap();
        let take_notices = || {
            let mut messages = MESSAGES.lock().unwrap();
            std::mem::take(&mut messages.as_mut().unwrap().notifications)
        };
        core.save_ram()[FLASH].fill(0x31);
        let mut expected = core.save_ram().to_vec();
        core.reset();
        core.run(RUNS);
        assert!(take_notices().is_empty());
        assert!(core.save_ram() == expected);
        // SAFETY: the replacement callback implements the same frontend ABI.
        unsafe { retro_set_environment(Some(replace_on_last_pak)) };
        core.reset();
        let notices = take_notices();
        assert_eq!(notices.len(), 1);
        assert!(notices[0].text.contains("unfinished"));
        assert_eq!(notices[0].details, details);
        assert_eq!(notices[0].save_size, SAVE_MEMORY_BYTES);
        assert!(core.save_ram() == expected);

        // Let the same command finish on the next boot. A reset now
        // keeps the erased sector and should not give another warning.
        core.run(26);
        expected[FLASH.start..FLASH.start + 16 * 1024].fill(0xff);
        assert!(core.save_ram() == expected);
        core.reset();
        assert!(take_notices().is_empty());
        assert!(core.save_ram() == expected);
    }
}

fn check_halt_notice(start_erase: bool) {
    let rom = flash_halt(start_erase);
    // A version 1 frontend receives an extended warning. A frontend that
    // declines the version query receives the legacy message.
    for (version, details) in [(Some(1), Some((2, 1, 0))), (None, None)] {
        let mut core = Core::load_with(&rom, || {
            *MESSAGES.lock().unwrap() = Some(MessageFrontend {
                version,
                accepts_extended: true,
                accepts_legacy: true,
                ..MessageFrontend::default()
            });
        })
        .unwrap();
        core.save_ram()[FLASH].fill(0x31);
        let committed = core.save_ram().to_vec();
        let take_notices = || {
            let mut messages = MESSAGES.lock().unwrap();
            std::mem::take(&mut messages.as_mut().unwrap().notifications)
        };

        for halt in 0..2 {
            if halt != 0 {
                core.reset();
                assert!(core.save_ram() == committed, "reset preserves the save");
            }
            assert!(
                take_notices().is_empty(),
                "load and reset do not send halt notices"
            );

            core.run(RUNS);
            let notices = take_notices();
            assert_eq!(notices.len(), 1, "one notice per halt");
            let notice = &notices[0];
            assert!(notice.text.contains("Reset"), "{}", notice.text);
            assert_eq!(
                notice.text.contains("unfinished"),
                start_erase,
                "{}",
                notice.text
            );
            // RETRO_LOG_WARN, RETRO_MESSAGE_TARGET_OSD, RETRO_MESSAGE_TYPE_NOTIFICATION.
            assert_eq!(notice.details, details);
            assert_eq!(notice.save_size, SAVE_MEMORY_BYTES);
            assert!(core.save_ram() == committed, "halt preserves the save");

            core.run(RUNS);
            assert!(
                take_notices().is_empty(),
                "further runs while halted do not repeat the notice"
            );
            assert!(
                core.save_ram() == committed,
                "halted runs preserve the save"
            );
            // The frontend still paces them.
            assert_eq!(played(&core), vec![None; (halt + 1) * 2 * RUNS]);
        }
    }
}

#[test]
fn cartridge_halt_warns_once_until_reset() {
    check_halt_notice(false);
}

#[test]
fn cartridge_halt_warns_about_unfinished_flash_and_preserves_the_save() {
    check_halt_notice(true);
}

/// The guest that counts in SRAM, then fills its framebuffer with red.
fn filling_counter() -> Vec<u8> {
    build(Parts {
        count: true,
        fill: true,
        pak: false,
        rumble: false,
        ports: false,
        audio: false,
        replay: false,
    })
}

#[cfg(not(feature = "rdp"))]
#[test]
fn a_drawing_guest_halts_until_reset_even_after_a_state() {
    let mut core = Core::load(&filling_counter()).unwrap();
    // The guest counts, then submits RDP work; with no renderer it halts.
    core.run(RUNS);
    assert_eq!(core.first_word(), 0);
    core.run(RUNS);
    assert_eq!(core.first_word(), 0, "a halted guest runs no further");
    // Every run passes the nominal black frame: cartridge video needs the
    // renderer.
    let frames = FRAMES.lock().unwrap().clone();
    assert_eq!(frames.len(), 2 * RUNS);
    assert!(
        frames
            .iter()
            .all(|&(w, h, black, _)| (w, h, black) == (320, 240, true))
    );
    // A state of the halted machine halts again where it stopped.
    let state = serialize();
    assert!(unserialize(&state));
    core.run(RUNS);
    assert_eq!(core.first_word(), 0, "a halted guest runs no further");
    core.reset();
    core.run(RUNS);
    assert_eq!(
        core.first_word(),
        1,
        "reset resumes with the committed save"
    );
}

/// The fallback renderer (#33) draws the guest's RDP fill, and each field's
/// scanout reaches the frontend's software video callback. CI runs this on
/// lavapipe.
#[cfg(feature = "rdp")]
#[test]
fn a_drawing_guest_is_rendered_into_the_software_frame() {
    let mut core = Core::load(&filling_counter()).unwrap();
    core.run(RUNS);
    assert_eq!(core.first_word(), 0);
    let frames = FRAMES.lock().unwrap().clone();
    assert_eq!(frames.len(), RUNS);
    // The guest's VI shows a 640-pixel, 240-line framebuffer; its centre is
    // red in the five bits each 5/5/5/1 channel specifies.
    let &(width, height, black, centre) = frames.last().unwrap();
    assert_eq!((width, height, black), (640, 240, false));
    let [b, g, r, _] = centre.to_le_bytes();
    assert_eq!([r >> 3, g >> 3, b >> 3], [31, 0, 0], "{centre:#010x}");
    // After a reset the guest counts again. The new boot repeats the
    // original presentation sequence, including any initial blank fields.
    FRAMES.lock().unwrap().clear();
    core.reset();
    core.run(RUNS);
    assert_eq!(core.first_word(), 1);
    assert_eq!(*FRAMES.lock().unwrap(), frames);
    let &(width, height, _, centre) = FRAMES.lock().unwrap().last().unwrap();
    assert_eq!((width, height), (640, 240));
    let [b, g, r, _] = centre.to_le_bytes();
    assert_eq!([r >> 3, g >> 3, b >> 3], [31, 0, 0]);

    // A frontend can load media and reset before requesting any video.
    // Only the final machine should draw, with the same cold scanouts.
    drop(core);
    let mut reloaded = Core::load(&filling_counter()).unwrap();
    reloaded.set_first_word(41);
    reloaded.save_ram()[PAK_COUNTER] = 7;
    reloaded.reset();
    reloaded.reset();
    reloaded.run(RUNS);
    assert_eq!(reloaded.first_word(), 42);
    assert_eq!(reloaded.save_ram()[PAK_COUNTER], 7);
    assert_eq!(*FRAMES.lock().unwrap(), frames);
}

#[cfg(feature = "rdp")]
#[test]
fn declined_video_keeps_drawing_and_restores_the_rendered_frame() {
    let mut core = Core::load_with(&filling_counter(), || {
        *AUDIO_VIDEO_ENABLE.lock().unwrap() = Some(AV_AUDIO);
    })
    .unwrap();
    core.run(RUNS);
    assert!(FRAMES.lock().unwrap().is_empty());
    assert_eq!(core.first_word(), 0);

    *AUDIO_VIDEO_ENABLE.lock().unwrap() = Some(AV_AUDIO | AV_VIDEO);
    core.run(1);
    let frames = FRAMES.lock().unwrap();
    assert_eq!(frames.len(), 1);
    let (width, height, black, centre) = frames[0];
    // The guest submitted its only RDP fill during the declined runs.
    assert_eq!((width, height, black), (640, 240, false));
    let [b, g, r, _] = centre.to_le_bytes();
    assert_eq!([r >> 3, g >> 3, b >> 3], [31, 0, 0], "{centre:#010x}");
}

// Like the other option setters, use only while holding the core's turn.
fn allow_rollback() {
    *PROTECT_OPTION.lock().unwrap() = Some(c"allow rollback");
}

/// Save a state into a buffer of the reported size.
fn serialize() -> Vec<u8> {
    // SAFETY: content is loaded; the buffer is writable for its size.
    unsafe {
        let mut state = vec![0xaa; retro_serialize_size()];
        assert!(retro_serialize(state.as_mut_ptr().cast(), state.len()));
        state
    }
}

fn unserialize(state: &[u8]) -> bool {
    // SAFETY: content is loaded; the buffer is readable for its size.
    unsafe { retro_unserialize(state.as_ptr().cast(), state.len()) }
}

fn check_state_output_buffers(state: &[u8]) {
    const CANARY: u8 = 0xa5;
    let size = state.len();
    let oversized = size + 17;
    let mut scratch = vec![CANARY; oversized + 3];
    // Leave a canary on each side and pass an address unaligned for u64.
    let start = 1 + usize::from(scratch[1..].as_ptr().cast::<u64>().is_aligned());

    let short = &mut scratch[start..][..size - 1];
    // SAFETY: the slice is writable for the supplied length.
    assert!(!unsafe { retro_serialize(short.as_mut_ptr().cast(), short.len()) });
    assert!(scratch.iter().all(|&byte| byte == CANARY));

    let out = &mut scratch[start..][..oversized];
    // SAFETY: the slice is writable for the supplied length.
    assert!(unsafe { retro_serialize(out.as_mut_ptr().cast(), out.len()) });
    // Restoring the fixed-size state below also checks its internal padding.
    assert!(&out[..size] == state, "oversized buffer changes the state");
    assert!(out[size..].iter().all(|&byte| byte == 0));
    assert!(scratch[..start].iter().all(|&byte| byte == CANARY));
    assert!(
        scratch[start + oversized..]
            .iter()
            .all(|&byte| byte == CANARY)
    );
}

/// Each passed frame as `FRAMES` records it.
type Frame = (c_uint, c_uint, bool, u32);

/// The frames and audio of `runs` runs.
fn record(core: &Core, runs: usize) -> (Vec<Frame>, Vec<[i16; 2]>) {
    FRAMES.lock().unwrap().clear();
    AUDIO.lock().unwrap().clear();
    core.run(runs);
    (
        FRAMES.lock().unwrap().clone(),
        AUDIO.lock().unwrap().clone(),
    )
}

fn capture_state_notices(extended: bool) {
    *MESSAGES.lock().unwrap() = Some(MessageFrontend {
        version: Some(1),
        accepts_extended: extended,
        accepts_legacy: true,
        ..MessageFrontend::default()
    });
}

fn take_state_notices() -> Vec<Notification> {
    std::mem::take(&mut MESSAGES.lock().unwrap().as_mut().unwrap().notifications)
}

fn assert_protection_notice(reason: &str) {
    let notices = take_state_notices();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].details, Some((2, 1, 0)));
    let text = &notices[0].text;
    let first_line = text.lines().next().unwrap();
    assert!(first_line.contains("No load"), "{text}");
    assert!(first_line.contains(&format!("({reason})")), "{text}");
}

#[test]
fn refused_states_warn_once_on_visible_play() {
    let rom = counter();
    for (context, extended) in [(Some(0), true), (None, false)] {
        let core = Core::load_with(&rom, || {
            capture_state_notices(extended);
            *STATE_CONTEXT.lock().unwrap() = context;
        })
        .unwrap();
        assert!(!unserialize(&[0]));
        assert!(!unserialize(&[1]));
        *AUDIO_VIDEO_ENABLE.lock().unwrap() = Some(AV_AUDIO);
        core.run(1);
        assert!(take_state_notices().is_empty());
        *AUDIO_VIDEO_ENABLE.lock().unwrap() = None;
        core.run(2);
        let notices = take_state_notices();
        assert_eq!(notices.len(), if extended { 1 } else { 2 });
        assert_eq!(notices[0].details, Some((2, 1, 0)));
        if !extended {
            assert!(notices[1].details.is_none());
        }
        // A small RetroArch window can show only the start of the first line.
        for notice in notices {
            assert_eq!(notice.text.lines().next(), Some("No load (state)"));
            assert!(notice.text.contains("log"));
        }
        for speculative in 1..=4 {
            *STATE_CONTEXT.lock().unwrap() = Some(speculative);
            assert!(!unserialize(&[0]));
        }
        core.run(1);
        assert!(take_state_notices().is_empty());
        *STATE_CONTEXT.lock().unwrap() = context;
        assert!(!unserialize(&[0]));
        // SAFETY: this test holds the loaded core's turn.
        unsafe { retro_unload_game() };
        assert!(core.load_content(None, &rom));
        core.run(1);
        assert!(take_state_notices().is_empty());
    }
}

/// The state as a core with another digest at `at` in its snapshot's header
/// writes it: of the sources at 20, or of the layout at 52.
fn from_another_core(state: &[u8], at: usize) -> Vec<u8> {
    let mut state = state.to_vec();
    let find = |tag: &[u8]| {
        let mut windows = state.windows(tag.len());
        windows.position(|window| window == tag).unwrap()
    };
    let host = find(b"pinch64/cartridge-snapshot/");
    let core = find(b"pinch64/snapshot/");
    // The host's header ends with the core's length and the digest that
    // binds the core's trailer. Zero padding follows the core's bytes.
    let digest = core - 32..core;
    let length = u64::from_le_bytes(state[core - 40..core - 32].try_into().unwrap());
    let end = core + usize::try_from(length).unwrap() - 4;
    state[core + at] ^= 1;
    let trailer = crc32fast::hash(&state[core..end]).to_le_bytes();
    state[end..end + 4].copy_from_slice(&trailer);
    let covered = [&state[host..digest.start], &trailer].concat();
    state[digest].copy_from_slice(&Sha256::digest(covered));
    state
}

#[test]
fn an_ordinary_load_takes_another_version_with_the_same_layout_and_says_so() {
    let mut core = Core::load_with(&counter(), || {
        capture_state_notices(true);
        *STATE_CONTEXT.lock().unwrap() = Some(0);
    })
    .unwrap();
    core.set_first_word(41);
    core.run(RUNS);
    let own = serialize();
    let expected = record(&core, 3);
    let other = from_another_core(&own, 20);
    let ahead = serialize();
    assert!(ahead != own);

    // Netplay, run-ahead and a frontend that doesn't say what the load is
    // for need this build.
    for context in [
        None,
        Some(1),
        Some(2),
        Some(3),
        Some(4),
        Some(c_uint::MAX >> 1),
    ] {
        *STATE_CONTEXT.lock().unwrap() = context;
        assert!(!unserialize(&other), "{context:?}");
        assert!(serialize() == ahead, "{context:?}");
    }
    *STATE_CONTEXT.lock().unwrap() = Some(0);
    // Another layout, alone or in another version.
    for refused in [
        from_another_core(&own, 52),
        from_another_core(&from_another_core(&own, 20), 52),
    ] {
        assert!(!unserialize(&refused));
        assert!(serialize() == ahead);
    }
    // The state plays on as this build's own does, and a warning still
    // waiting for the earlier refusals gives way to the new notice.
    assert!(unserialize(&other));
    assert!(serialize() == own, "a new state is this version's own");
    assert!(record(&core, 3) == expected);
    let notices = take_state_notices();
    assert_eq!(notices.len(), 1);
    let first_line = notices[0].text.lines().next();
    assert_eq!(first_line, Some("State from another version"));

    // This version's own state says nothing, and withdraws the notice.
    assert!(unserialize(&other));
    assert!(unserialize(&own));
    core.run(1);
    assert!(take_state_notices().is_empty());

    // Save protection still decides.
    drop(core);
    let mut newer = Core::load_with(&counter(), || {
        capture_state_notices(true);
        *STATE_CONTEXT.lock().unwrap() = Some(0);
    })
    .unwrap();
    newer.set_first_word(70);
    assert!(!unserialize(&other));
    newer.run(RUNS);
    assert_eq!(newer.first_word(), 71);
    assert_protection_notice("save");
}

#[test]
fn only_an_ordinary_retry_withdraws_a_pending_load_warning() {
    for ordinary in [Some(0), None] {
        let mut core = Core::load_with(&counter(), || {
            capture_state_notices(true);
            *STATE_CONTEXT.lock().unwrap() = ordinary;
        })
        .unwrap();
        core.set_first_word(41);
        let stale = serialize();
        core.run(RUNS);
        assert_eq!(core.first_word(), 42);
        let retry = serialize();

        // The refusal is still queued when the player tries a compatible
        // state, even if the frontend has run an audio-only frame.
        assert!(!unserialize(&stale));
        *AUDIO_VIDEO_ENABLE.lock().unwrap() = Some(AV_AUDIO);
        core.run(1);
        *AUDIO_VIDEO_ENABLE.lock().unwrap() = None;
        assert!(take_state_notices().is_empty());
        assert!(serialize() != retry);
        assert!(unserialize(&retry));
        assert!(serialize() == retry);
        core.run(1);
        assert!(take_state_notices().is_empty(), "retry {ordinary:?}");
        assert_eq!(core.first_word(), 42);

        // The frontend can also withdraw its environment altogether.
        assert!(!unserialize(&stale));
        // SAFETY: this frontend owns the loaded core and its callbacks.
        unsafe { retro_set_environment(None) };
        assert!(unserialize(&retry));
        // SAFETY: reinstall the same callback before the next run.
        unsafe { retro_set_environment(Some(environment)) };
        core.run(1);
        assert!(take_state_notices().is_empty(), "environment handoff");

        // Background restores say nothing about the player's last attempt.
        for background in 1..=4 {
            assert!(!unserialize(&stale));
            *STATE_CONTEXT.lock().unwrap() = Some(background);
            assert!(unserialize(&retry));
            *STATE_CONTEXT.lock().unwrap() = ordinary;
            core.run(1);
            assert_protection_notice("save");
        }
    }
}

#[test]
fn states_before_first_run_capture_frontend_sram_without_consuming_it() {
    let rom = counter();
    let mut core = Core::load_with(&rom, allow_rollback).unwrap();
    core.set_first_word(41);
    core.save_ram()[PAK_COUNTER] = 55;
    let before = serialize();
    assert_eq!(core.first_word(), 41);
    assert_eq!(core.save_ram()[PAK_COUNTER], 55);
    // A frontend can prepare state buffers before finishing the SRAM load.
    core.set_first_word(70);
    core.save_ram()[PAK_COUNTER] = 88;
    core.run(RUNS);
    assert_eq!(core.first_word(), 71);
    assert_eq!(core.save_ram()[PAK_COUNTER], 88);
    assert!(unserialize(&before));
    core.run(RUNS);
    assert_eq!(core.first_word(), 42);
    assert_eq!(core.save_ram()[PAK_COUNTER], 55);

    drop(core);
    let mut fresh = Core::load_with(&rom, allow_rollback).unwrap();
    fresh.set_first_word(23);
    fresh.reset();
    let reset = serialize();
    fresh.set_first_word(38);
    fresh.run(RUNS);
    assert_eq!(fresh.first_word(), 39);
    assert!(unserialize(&reset));
    fresh.run(RUNS);
    assert_eq!(fresh.first_word(), 24);
}

#[test]
fn only_a_successful_pre_run_restore_supersedes_frontend_memory() {
    let rom = counter();
    for accepted in [false, true] {
        let mut core = Core::load(&rom).unwrap();
        core.set_first_word(41);
        core.save_ram()[PAK_COUNTER] = 55;
        let mut state = serialize();
        if !accepted {
            state[0] ^= 1;
        }
        assert_eq!(unserialize(&state), accepted);

        // The frontend finishes loading its files before the first field.
        core.set_first_word(70);
        core.save_ram()[PAK_COUNTER] = 88;
        core.run(RUNS);
        assert_eq!(
            (core.first_word(), core.save_ram()[PAK_COUNTER]),
            if accepted { (42, 55) } else { (71, 88) }
        );
    }
}

/// A cartridge state (#13) restores the machine, its save and, with `rdp`,
/// the renderer: every restore of the same state plays and shows the same
/// fields, also in a newly loaded core before its first run.
#[test]
fn a_cartridge_state_replays_the_same_fields_and_save() {
    let rom = build(Parts {
        count: true,
        fill: cfg!(feature = "rdp"),
        pak: false,
        rumble: false,
        ports: false,
        audio: true,
        replay: true,
    });
    let mut core = Core::load_with(&rom, allow_rollback).unwrap();
    // SAFETY: content is loaded.
    let size = unsafe { retro_serialize_size() };
    assert!(size > 4 << 20, "RDRAM alone is 4 MiB: {size}");
    core.run(RUNS);
    // Erased SRAM reads all ones, so the first boot counts to zero.
    assert_eq!(core.first_word(), 0);
    let state = serialize();
    // libretro.h: the size stays fixed while the content is loaded.
    assert_eq!(unsafe { retro_serialize_size() }, size);
    check_state_output_buffers(&state);

    assert!(unserialize(&state));
    let expected = record(&core, RUNS);
    assert!(!expected.1.is_empty(), "the guest plays audio");
    #[cfg(feature = "rdp")]
    {
        let &(width, height, black, centre) = expected.0.last().unwrap();
        assert_eq!((width, height, black), (640, 240, false));
        let [b, g, r, _] = centre.to_le_bytes();
        assert_eq!([r >> 3, g >> 3, b >> 3], [31, 0, 0], "{centre:#010x}");
    }

    // A reset boots again and counts; the state brings the old save back.
    core.reset();
    core.run(RUNS);
    assert_eq!(core.first_word(), 1);
    let mut damaged = state.clone();
    damaged[size / 2] ^= 1;
    assert!(!unserialize(&damaged));
    assert!(!unserialize(&state[..size / 2]));
    assert_eq!(core.first_word(), 1, "a refused state changes nothing");
    assert!(unserialize(&state));
    // Save memory is written only by runs, which frontends do not overlap
    // with their reads.
    assert_eq!(core.first_word(), 1);
    assert_eq!(record(&core, RUNS), expected);
    assert_eq!(core.first_word(), 0, "save memory follows the state");
    assert_eq!(serialize().len(), size);

    // Before the first run of a new load, the frontend's save file must not
    // replace the restored machine.
    drop(core);
    let mut fresh = Core::load_with(&rom, allow_rollback).unwrap();
    fresh.set_first_word(41);
    assert!(unserialize(&state));
    assert_eq!(record(&fresh, RUNS), expected);
    assert_eq!(fresh.first_word(), 0);

    // Another cartridge refuses it.
    drop(fresh);
    let _other = Core::load_with(&counter(), allow_rollback).unwrap();
    assert!(!unserialize(&state));
}

/// Counts in RDRAM, as fast as its engine runs it, and once in SRAM.
#[cfg(target_arch = "x86_64")]
fn pace_probe() -> Vec<u8> {
    let mut code = vec![
        0x3c08_a460, // lui t0, PI
        0x3c0e_8020, // lui t6, 0x8020: the counter
    ];
    configure_ntsc_vi(&mut code);
    code.extend([
        0x8dcf_0000, // loop: lw t7, 0(t6)
        0x25ef_0001, // addiu t7, t7, 1
        0x1000_fffd, // b loop
        0xadcf_0000, // sw t7, 0(t6)
    ]);
    compatibility_rom(code, true)
}

/// The engines take different times for the same code, so a guest's count in
/// one field tells which of them ran it.
#[cfg(target_arch = "x86_64")]
#[test]
fn only_an_explicit_choice_at_load_leaves_the_fast_engine() {
    let rom = pace_probe();
    let load = |choice| {
        Core::load_with(&rom, || {
            allow_rollback();
            *ENGINE_OPTION.lock().unwrap() = choice;
        })
        .unwrap()
    };
    let field = |core: &mut Core| {
        let before = system_word(core.system_ram(), 0x20_0000);
        core.run(1);
        system_word(core.system_ram(), 0x20_0000) - before
    };
    let play = |core: &mut Core| {
        core.run(RUNS);
        field(core)
    };
    let accurate = play(&mut load(Some(c"accurate")));
    let fast = play(&mut load(Some(c"fast")));
    let near = |pace: u32, engine: u32| pace.abs_diff(engine) < engine / 500;
    assert!(
        accurate > 1000 && !near(fast, accurate),
        "{fast} {accurate}"
    );
    for other in [None, Some(c"exact"), Some(c"Accurate"), Some(c"")] {
        assert_eq!(play(&mut load(other)), fast, "{other:?}");
    }

    // The choice lasts from load to unload, over a reset and a state load.
    for (choice, own, other, others) in [
        (c"accurate", accurate, c"fast", fast),
        (c"fast", fast, c"accurate", accurate),
    ] {
        let mut core = load(Some(choice));
        *ENGINE_OPTION.lock().unwrap() = Some(other);
        *OPTION_UPDATE.lock().unwrap() = Some(true);
        assert_eq!(play(&mut core), own, "{choice:?} after an update");
        *OPTION_UPDATE.lock().unwrap() = None;
        core.reset();
        assert_eq!(play(&mut core), own, "{choice:?} after a reset");
        let state = serialize();
        let ahead = [field(&mut core), field(&mut core)];
        assert!(unserialize(&state));
        assert_eq!([field(&mut core), field(&mut core)], ahead, "{choice:?}");
        drop(core);

        // The other engine goes on from the state at its own pace.
        let mut core = load(Some(other));
        assert!(unserialize(&state));
        core.run(1);
        let pace = field(&mut core);
        assert!(near(pace, others), "{pace} {others} from {choice:?}");
    }
}

#[test]
fn a_direct_load_program_still_offers_states_and_no_save_memory() {
    let program = include_bytes!("../../../cases/m1-input-video-audio/program.bin");
    let mut core = Core::load(program).unwrap();
    core.run(2);
    assert!(core.save_ram().is_empty());
    // SAFETY: content is loaded.
    assert!(unsafe { retro_serialize_size() } > 0);
    let state = serialize();
    check_state_output_buffers(&state);
    assert!(unserialize(&state));
    // Keeps the rlib, and so the core's entry points, linked.
    let _ = retro::RetroPad::default();
}

/// The rumble guest, on an image that declares no save board.
fn rumbler() -> Vec<u8> {
    build(Parts {
        count: false,
        fill: false,
        pak: false,
        rumble: true,
        ports: false,
        audio: false,
        replay: false,
    })
}

/// Load `content` with controller 1's Pak option set to `pak` and rumble
/// offered; the settings are put back when the returned core drops.
fn load_with_pak(pak: Option<&'static std::ffi::CStr>, content: &[u8]) -> PakCore {
    load_with_paks([pak, None, None, None], content)
}

/// Load `content` with each controller's Pak option set as in `paks` and
/// rumble offered; the settings are put back when the returned core drops.
fn load_with_paks(paks: [Option<&'static std::ffi::CStr>; 4], content: &[u8]) -> PakCore {
    let core = Core::load_with(content, || {
        *PAK_OPTION.lock().unwrap() = paks;
        *OFFER_RUMBLE.lock().unwrap() = true;
    })
    .unwrap();
    PakCore(core)
}

/// A core loaded with frontend settings that are restored on drop.
struct PakCore(Core);

impl Drop for PakCore {
    fn drop(&mut self) {
        *OPTION_UPDATE.lock().unwrap() = None;
        *PAK_OPTION.lock().unwrap() = [None; 4];
        *OFFER_RUMBLE.lock().unwrap() = false;
    }
}

const ON: (c_uint, c_uint, u16) = (0, RUMBLE_STRONG, u16::MAX);
const OFF: (c_uint, c_uint, u16) = (0, RUMBLE_STRONG, 0);

#[test]
fn rewinding_steps_back_one_state_at_a_time_until_a_save_write() {
    // A frontend's rewind saves a state every run, then loads them newest
    // first (#37). Each load must continue the same timeline. Under the
    // default save protection, rewinding past the guest's save write stops
    // there with a notice and changes nothing; "allow rollback" crosses it.
    let rom = counter();
    for rollback in [false, true] {
        let mut core = Core::load_with(&rom, || {
            capture_state_notices(true);
            *STATE_CONTEXT.lock().unwrap() = Some(0);
            if rollback {
                allow_rollback();
            }
        })
        .unwrap();
        core.set_first_word(41);
        // The first state comes before the first run, which boots the guest
        // and writes its count.
        let mut timeline = vec![(serialize(), core.first_word())];
        for _ in 0..2 * RUNS {
            core.run(1);
            timeline.push((serialize(), core.first_word()));
        }
        let (latest, progress) = timeline.last().unwrap().clone();
        assert_eq!(progress, 42);
        assert_eq!(timeline[0].1, 41);
        let written = timeline.iter().position(|(_, word)| *word == 42).unwrap();
        take_state_notices();

        for step in (0..timeline.len() - 1).rev() {
            let (state, word) = &timeline[step];
            if *word != progress && !rollback {
                assert!(!unserialize(state), "step {step}");
                let current = &timeline[step + 1].0;
                assert!(serialize() == *current, "a refused rewind changes nothing");
                assert_eq!(step + 1, written, "only the save write stops rewind");
                // The player sees why at the next visible run. A frontend
                // keeps loading the refused state before each run while
                // rewind is held; that reports nothing more.
                core.run(1);
                assert_protection_notice("save");
                for _ in 0..3 {
                    assert!(!unserialize(state));
                    core.run(1);
                }
                assert!(take_state_notices().is_empty());
                // After a run without a refusal, a new attempt is reported.
                core.run(1);
                assert!(!unserialize(state));
                core.run(1);
                assert_protection_notice("save");
                // A refused run-ahead load warns no one and starts no streak.
                core.run(1);
                *STATE_CONTEXT.lock().unwrap() = Some(1);
                assert!(!unserialize(state));
                *STATE_CONTEXT.lock().unwrap() = Some(0);
                assert!(!unserialize(state));
                core.run(1);
                assert_protection_notice("save");
                break;
            }
            assert!(unserialize(state), "step {step}");
            assert!(take_state_notices().is_empty());
            // Played forward again, the restored state reaches the next one.
            core.run(1);
            assert!(serialize() == timeline[step + 1].0, "step {step}");
            assert!(unserialize(state));
            if step == 0 {
                assert!(rollback);
                // Save memory follows the state once the next run publishes it.
                core.run(1);
                assert_eq!(core.first_word(), timeline[1].1);
            }
        }
        // Matching progress still loads.
        assert!(unserialize(&latest));
    }
}

#[test]
fn only_explicit_rollback_can_replace_newer_progress_on_state_load() {
    let rom = counter();
    let mut source = Core::load(&rom).unwrap();
    source.set_first_word(41);
    let older = serialize();
    // SET_VARIABLES advertises the first value as the frontend default.
    let advertised = {
        let options = DECLARED.lock().unwrap();
        let (_, text) = options
            .iter()
            .find(|(key, _)| key == "pinch64_protect_saves")
            .unwrap();
        match text.split_once("; ").unwrap().1.split('|').next().unwrap() {
            "enabled" => c"enabled",
            "allow rollback" => c"allow rollback",
            other => panic!("unknown save protection value {other}"),
        }
    };
    drop(source);

    for (choice, accepted, result) in [
        (Some(advertised), false, 71),
        // Earlier versions advertised disabled first. A frontend could
        // persist it without the player ever touching the option.
        (Some(c"disabled"), false, 71),
        (None, false, 71),
        (Some(c"allow rollback!"), false, 71),
        (Some(c"allow rollback"), true, 42),
    ] {
        let mut core = Core::load_with(&rom, || {
            *PROTECT_OPTION.lock().unwrap() = choice;
        })
        .unwrap();
        core.set_first_word(70);
        let newer = core.save_ram().to_vec();
        // A live option edit does not change the decision for this load.
        *PROTECT_OPTION.lock().unwrap() = Some(if accepted {
            c"enabled"
        } else {
            c"allow rollback"
        });
        // RetroArch's Block SRAM Overwrite puts the backup back before
        // retro_run. The next guest run can publish a different value.
        assert_eq!(unserialize(&older), accepted, "{choice:?}");
        assert!(core.save_ram() == newer, "published before a run");
        core.save_ram().copy_from_slice(&newer);
        core.run(RUNS);
        assert_eq!(core.first_word(), result, "{choice:?}");
        assert!(unserialize(&serialize()), "matching progress can resume");
    }
}

#[test]
fn protected_state_loads_check_the_board_and_each_mounted_pak() {
    let rom = counter();
    let load = || {
        PakCore(
            Core::load_with(&rom, || {
                *PROTECT_OPTION.lock().unwrap() = Some(c"enabled");
                *PAK_OPTION.lock().unwrap() = [Some(c"memory"); 4];
            })
            .unwrap(),
        )
    };
    let mut source = load();
    source.0.set_first_word(41);
    let state = serialize();
    drop(source);

    let mut target = load();
    capture_state_notices(true);
    target.0.set_first_word(70);
    assert!(!unserialize(&state));
    target.0.run(RUNS);
    assert_protection_notice("save");
    assert_eq!(target.0.first_word(), 71);
    assert!(!unserialize(&state));
    assert!(unserialize(&serialize()), "matching progress can resume");
    drop(target);

    for port in 0..4 {
        let mut target = load();
        capture_state_notices(true);
        target.0.set_first_word(41);
        let offset = PAK_COUNTER + port * PAK.len();
        target.0.save_ram()[offset] ^= 1;
        let before = target.0.save_ram()[offset];
        assert!(!unserialize(&state), "port {}", port + 1);
        target.0.run(RUNS);
        assert_protection_notice("Pak");
        assert_eq!(target.0.save_ram()[offset], before);
    }
}

#[test]
fn early_reset_checks_protection_against_the_completed_frontend_load() {
    let mut core = PakCore(
        Core::load_with(&counter(), || {
            *PROTECT_OPTION.lock().unwrap() = Some(c"enabled");
            *PAK_OPTION.lock().unwrap() = [Some(c"memory"); 4];
        })
        .unwrap(),
    );
    core.0.set_first_word(41);
    core.0.reset();
    let before = serialize();
    // Only the last card changed since the reset.
    let offset = PAK_COUNTER + 3 * PAK.len();
    core.0.save_ram()[offset] ^= 1;
    let loaded = core.0.save_ram()[offset];
    assert!(!unserialize(&before));
    assert_eq!(core.0.save_ram()[offset], loaded);
    core.0.set_first_word(70);
    core.0.run(RUNS);
    assert_eq!(core.0.first_word(), 71);
    assert_eq!(core.0.save_ram()[offset], loaded);
}

#[test]
fn reset_keeps_restored_controller_paks_until_the_next_run() {
    let rom = pak_counter();
    let cards = [Some(c"memory"); 4];
    for (case, reinsert) in [("removed", false), ("reinserted", true)] {
        let mut core = PakCore(
            Core::load_with(&rom, || {
                allow_rollback();
                *PAK_OPTION.lock().unwrap() = cards;
                *OFFER_RUMBLE.lock().unwrap() = true;
            })
            .unwrap(),
        );
        let mut restored = core.0.save_ram().to_vec();
        for (port, pak) in restored[PAKS].chunks_exact_mut(PAK.len()).enumerate() {
            pak.fill(0x20 + port as u8);
        }
        core.0.save_ram().copy_from_slice(&restored);
        let state = serialize();

        let mut current = restored.clone();
        current[PAKS].fill(0x62);
        core.0.save_ram().copy_from_slice(&current);
        assert!(unserialize(&state));
        assert!(
            core.0.save_ram() == current.as_slice(),
            "{case}: published at restore"
        );

        *PAK_OPTION.lock().unwrap() = [Some(c"none"); 4];
        core.0.reset();
        assert!(
            core.0.save_ram() == current.as_slice(),
            "{case}: published at removal"
        );

        if reinsert {
            // Reinsert three cards at reset and the fourth via live options.
            let mut choices = cards;
            choices[3] = Some(c"none");
            *PAK_OPTION.lock().unwrap() = choices;
            core.0.reset();
            change_option(3, c"memory");
            assert!(
                core.0.save_ram() == current.as_slice(),
                "{case}: published at reinsertion"
            );
            core.0.run(RUNS);
            // The guest increments the restored counter and zeros the rest
            // of its block. The remaining cards retain their restored bytes.
            let block = &mut restored[PAK_COUNTER..][..32];
            block[0] += 1;
            block[1..].fill(0);
        } else {
            core.0.run(1);
        }
        assert!(
            core.0.save_ram() == restored.as_slice(),
            "{case}: restored cards lost"
        );
    }
}

#[test]
fn the_expansion_pak_option_follows_the_four_controller_pak_options() {
    let _core = Core::load(&pak_counter()).unwrap();
    let declared = DECLARED.lock().unwrap().clone();
    assert_eq!(
        declared,
        [
            (
                "pinch64_pak1".to_owned(),
                "Controller 1 Pak (auto on reset, remove via none); auto|memory|rumble|none|transfer"
                    .to_owned()
            ),
            (
                "pinch64_pak2".to_owned(),
                "Controller 2 Pak (auto on reset, remove via none); auto|memory|rumble|none|transfer"
                    .to_owned()
            ),
            (
                "pinch64_pak3".to_owned(),
                "Controller 3 Pak (auto on reset, remove via none); auto|memory|rumble|none|transfer"
                    .to_owned()
            ),
            (
                "pinch64_pak4".to_owned(),
                "Controller 4 Pak (auto on reset, remove via none); auto|memory|rumble|none|transfer"
                    .to_owned()
            ),
            (
                "pinch64_expansion_pak".to_owned(),
                "Expansion Pak (reload game); auto|disabled|enabled".to_owned()
            ),
            (
                "pinch64_protect_saves".to_owned(),
                "Protect saves from state loads (reload game); enabled|allow rollback".to_owned()
            ),
            (
                "pinch64_homebrew_eeprom".to_owned(),
                "Homebrew EEPROM writes (reload game); timed|buffered".to_owned()
            ),
            (
                "pinch64_stick_deadzone".to_owned(),
                "Left stick dead zone; standard|frontend".to_owned()
            ),
            (
                "pinch64_voice_unit".to_owned(),
                "Voice Recognition Unit (reload game, controller 1 Select picks a word, L3 says it); auto|off|controller 4|controller 3|controller 2".to_owned()
            ),
            (
                "pinch64_mouse".to_owned(),
                "N64 Mouse (reload game, reads the frontend's mouse for that port); auto|off|controller 1|controller 2|controller 3|controller 4".to_owned()
            ),
            (
                "pinch64_bio_sensor".to_owned(),
                "Bio Sensor in controller 1 (reload game, replaces its Pak); off|40 bpm|50 bpm|60 bpm|70 bpm|80 bpm|90 bpm|100 bpm|110 bpm|120 bpm|130 bpm|140 bpm|150 bpm".to_owned()
            ),
            (
                "pinch64_debug_boards".to_owned(),
                "Homebrew debug boards (reload game, IS-Viewer 64 and SummerCart64 USB text go to the log); off|on".to_owned()
            ),
            (
                "pinch64_gameshark_button".to_owned(),
                "GameShark button for 88, 89, A8 and A9 cheats (reload game, controller 1 Select, not with a Voice Recognition Unit); off|on".to_owned()
            ),
            // The fast engine is qualified on x86-64 only.
            #[cfg(target_arch = "x86_64")]
            (
                "pinch64_engine".to_owned(),
                "Engine (reload game, fast needs less CPU but times games less exactly); fast|accurate".to_owned()
            ),
        ]
    );
    // RetroArch splits a value at its first "; ": a second one would put
    // the rest of the description into the first choice.
    for (key, value) in &declared {
        assert_eq!(value.matches("; ").count(), 1, "{key}");
    }
}

fn change_option(port: usize, value: &'static std::ffi::CStr) {
    PAK_OPTION.lock().unwrap()[port] = Some(value);
    *OPTION_UPDATE.lock().unwrap() = Some(true);
}

#[test]
fn live_pak_removal_and_reinsertion_keep_each_card_and_the_running_game() {
    for port in 0..4 {
        let rom = build_guest(
            Parts {
                count: true,
                fill: false,
                pak: true,
                rumble: false,
                ports: false,
                audio: false,
                replay: false,
            },
            port,
            AUDIO_FRAMES,
            true,
        );
        let mut choices = [Some(c"none"); 4];
        choices[port] = Some(c"memory");
        let mut core = load_with_paks(choices, &rom);
        let address = core.0.address();
        core.0.set_first_word(41);
        let at = PAK_COUNTER + port * PAK.len();
        core.0.save_ram()[PAKS].fill(0x42);
        core.0.run(RUNS);
        let first = core.0.save_ram()[at];
        assert!(first > 0x42);

        change_option(port, c"none");
        core.0.run(RUNS);
        let removed = core.0.save_ram().to_vec();
        assert!(removed[at] >= first);
        core.0.run(RUNS);
        assert_eq!(core.0.save_ram(), removed);
        change_option(port, c"memory");
        core.0.run(RUNS);
        let resumed = core.0.save_ram()[at];
        assert!(resumed > removed[at]);
        assert_eq!(core.0.first_word(), 42);
        assert_eq!(core.0.address(), address);
        let mut expected = vec![0x42; PAKS.len()];
        expected[at - PAKS.start..][..32].fill(0);
        expected[at - PAKS.start] = resumed;
        assert_eq!(core.0.save_ram()[PAKS], expected);
    }
}

#[test]
fn live_pak_changes_require_explicit_removal_and_retry_a_refused_motor_stop() {
    let core = load_with_pak(Some(c"rumble"), &rumbler());
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON]);
    *MESSAGES.lock().unwrap() = Some(MessageFrontend {
        accepts_legacy: true,
        ..MessageFrontend::default()
    });
    change_option(0, c"auto");
    core.0.run(1);
    assert_eq!(rumble_calls(), [ON]);
    change_option(0, c"unknown");
    core.0.run(1);
    assert!(
        MESSAGES
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .commands
            .is_empty()
    );
    change_option(0, c"memory");
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON]);
    {
        let messages = MESSAGES.lock().unwrap();
        let notices = &messages.as_ref().unwrap().notifications;
        assert_eq!(notices.len(), 1);
        assert!(notices[0].text.contains("none"));
    }
    *REFUSE_RUMBLE.lock().unwrap() = Some(OFF);
    change_option(0, c"none");
    core.0.run(1);
    assert_eq!(rumble_calls(), [ON, OFF]);
    *REFUSE_RUMBLE.lock().unwrap() = None;
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON, OFF, OFF]);
}

#[test]
fn a_rumble_pak_vibrates_controller_1_while_the_guest_runs_its_motor() {
    let mut core = load_with_pak(Some(c"rumble"), &rumbler());
    core.0.run(RUNS);
    // Told once, not every run.
    assert_eq!(rumble_calls(), [ON]);
    // The Pak region stays as the frontend left it.
    assert!(fresh_except(core.0.save_ram(), 0..0));
    // A reset stops the motor, and the guest starts it again.
    core.0.reset();
    assert_eq!(rumble_calls(), [ON, OFF]);
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON, OFF, ON]);
    // With no update support a changed choice waits for reset.
    PAK_OPTION.lock().unwrap()[0] = Some(c"none");
    core.0.run(RUNS);
    assert_eq!(rumble_calls().len(), 3);
    core.0.reset();
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON, OFF, ON, OFF]);
    PAK_OPTION.lock().unwrap()[0] = Some(c"rumble");
    core.0.reset();
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON, OFF, ON, OFF, ON]);
    // Unloading stops it.
    // Dropping the core unloads again, which is allowed with nothing loaded.
    let _core = returns(core, retro_unload_game);
    assert_eq!(rumble_calls(), [ON, OFF, ON, OFF, ON, OFF]);
}

#[test]
fn reset_balances_a_refused_rumble_start_once() {
    let core = load_with_pak(Some(c"rumble"), &rumbler());
    *REFUSE_RUMBLE.lock().unwrap() = Some(ON);
    core.0.run(RUNS * 2);
    assert_eq!(rumble_calls(), [ON]);
    *REFUSE_RUMBLE.lock().unwrap() = Some(OFF);
    let core = returns(core, retro_reset);
    assert_eq!(rumble_calls(), [ON, OFF]);
    // The guest's new motor start succeeds while the frontend still refuses stops.
    core.0.run(RUNS * 2);
    assert_eq!(rumble_calls(), [ON, OFF, ON]);
    *REFUSE_RUMBLE.lock().unwrap() = None;
    let _core = returns(core, retro_deinit);
    assert_eq!(rumble_calls(), [ON, OFF, ON, OFF]);
}

#[test]
fn disconnecting_port_2_balances_a_refused_rumble_start_once() {
    let core = load_with_paks([None, Some(c"rumble"), None, None], &rumbler_2());
    *REFUSE_RUMBLE.lock().unwrap() = Some(ON_2);
    core.0.run(RUNS * 2);
    assert_eq!(rumble_calls(), [ON_2]);

    *REFUSE_RUMBLE.lock().unwrap() = Some(OFF_2);
    // SAFETY: the frontend repeats its device choice while content is loaded.
    unsafe {
        retro_set_controller_port_device(1, DEVICE_NONE);
        retro_set_controller_port_device(1, DEVICE_NONE);
    }
    assert_eq!(rumble_calls(), [ON_2, OFF_2]);
    core.0.run(RUNS * 2);
    assert_eq!(rumble_calls(), [ON_2, OFF_2]);

    // SAFETY: content is still loaded when the frontend reconnects port 2.
    unsafe { retro_set_controller_port_device(1, DEVICE_JOYPAD) };
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON_2, OFF_2]);

    core.0.reset();
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON_2, OFF_2, ON_2]);
    *REFUSE_RUMBLE.lock().unwrap() = None;
    let _core = returns(core, retro_unload_game);
    assert_eq!(rumble_calls(), [ON_2, OFF_2, ON_2, OFF_2]);
}

#[test]
fn disconnect_inside_start_waits_for_the_result_before_stopping() {
    for accepted in [false, true] {
        let core = load_with_pak(Some(c"rumble"), &rumbler());
        *DISCONNECT_DURING_START.lock().unwrap() = Some(accepted);
        *REFUSE_RUMBLE.lock().unwrap() = Some(OFF);
        let core = returns(core, retro_run);
        assert_eq!(rumble_calls(), [ON, OFF]);
        *REFUSE_RUMBLE.lock().unwrap() = None;
        core.0.run(RUNS);
        let _core = returns(core, retro_unload_game);
        if accepted {
            assert_eq!(rumble_calls(), [ON, OFF, OFF]);
        } else {
            assert_eq!(rumble_calls(), [ON, OFF]);
        }
    }
}

#[test]
fn retry_refused_rumble_stop_on_the_next_run() {
    let core = load_with_paks([None, Some(c"rumble"), None, None], &rumbler_2());
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON_2]);
    *REFUSE_RUMBLE.lock().unwrap() = Some(OFF_2);
    // SAFETY: the frontend repeats its device choice while paused.
    unsafe {
        retro_set_controller_port_device(1, DEVICE_NONE);
        retro_set_controller_port_device(1, DEVICE_NONE);
    }
    assert_eq!(rumble_calls(), [ON_2, OFF_2]);
    let core = returns(core, retro_run);
    assert_eq!(rumble_calls(), [ON_2, OFF_2, OFF_2]);
    *REFUSE_RUMBLE.lock().unwrap() = None;
    let core = returns(core, retro_run);
    assert_eq!(rumble_calls(), [ON_2, OFF_2, OFF_2, OFF_2]);
    core.0.run(RUNS);
    let _core = returns(core, retro_unload_game);
    assert_eq!(rumble_calls(), [ON_2, OFF_2, OFF_2, OFF_2]);
}

#[test]
fn retry_refused_rumble_stop_at_unload_after_reset() {
    let core = load_with_pak(Some(c"rumble"), &rumbler());
    core.0.run(RUNS);
    *REFUSE_RUMBLE.lock().unwrap() = Some(OFF);
    let core = returns(core, retro_reset);
    assert_eq!(rumble_calls(), [ON, OFF]);
    *REFUSE_RUMBLE.lock().unwrap() = None;
    let _core = returns(core, retro_unload_game);
    assert_eq!(rumble_calls(), [ON, OFF, OFF]);
}

#[test]
fn deinit_stops_a_running_motor() {
    let core = load_with_pak(Some(c"rumble"), &rumbler());
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON]);
    // A frontend may deinit without unloading first.
    let _core = returns(core, retro_deinit);
    assert_eq!(rumble_calls(), [ON, OFF]);
}

#[test]
fn disconnecting_port_1_stops_its_rumble() {
    let core = load_with_pak(Some(c"rumble"), &rumbler());
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON]);
    let active = serialize();
    // SAFETY: content is loaded. Neither change advances the guest.
    unsafe { retro_set_controller_port_device(3, DEVICE_NONE) };
    assert_eq!(rumble_calls(), [ON]);
    unsafe { retro_set_controller_port_device(0, DEVICE_NONE) };
    assert_eq!(rumble_calls(), [ON, OFF]);
    assert!(serialize() == active);
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON, OFF]);
    // Reconnection alone does not restart the motor.
    // SAFETY: the core is still loaded.
    unsafe { retro_set_controller_port_device(0, DEVICE_JOYPAD) };
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON, OFF]);
}

#[test]
fn replug_during_restore_cancels_the_second_pending_start() {
    let mut code = Vec::new();
    for frame in 0..4 {
        code.extend(pif_exchange(PAK_FRAMES + frame * 0x40));
    }
    code.extend([0x1000_ffff, 0]); // idle
    code.resize(((PAK_FRAMES - 0x400) / 4) as usize, 0);
    for port in [0, 1] {
        code.extend(pif_frame(port, &[1, 3, 0], 3));
        let mut motor = [1; 37];
        motor[..5].copy_from_slice(&[35, 1, 3, 0xc0, 0x1b]);
        code.extend(pif_frame(port, &motor, 1));
    }
    let rumble = Some(c"rumble");
    let core = load_with_paks(
        [rumble, rumble, None, None],
        &compatibility_rom(code, false),
    );
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON, ON_2]);
    let active = serialize();
    core.0.reset();
    RUMBLE.lock().unwrap().clear();
    *REPLUG_SECOND.lock().unwrap() = true;
    assert!(unserialize(&active));
    let _core = returns(core, retro_unload_game);
    assert_eq!(rumble_calls(), [ON, OFF]);
}

#[test]
fn restoring_an_active_motor_respects_the_current_frontend_port() {
    let core = load_with_pak(Some(c"rumble"), &rumbler());
    core.0.run(RUNS);
    let active = serialize();
    // SAFETY: the port changes between calls while content is loaded.
    unsafe { retro_set_controller_port_device(0, DEVICE_NONE) };
    core.0.run(1);
    assert_eq!(rumble_calls(), [ON, OFF]);
    assert!(unserialize(&active));
    // A paused frontend might not request another field for a long time.
    assert_eq!(rumble_calls(), [ON, OFF]);
    assert!(
        serialize() == active,
        "guest motor still belongs to the state"
    );
    core.0.run(1);
    assert_eq!(rumble_calls(), [ON, OFF]);

    // SAFETY: the core is still loaded.
    unsafe { retro_set_controller_port_device(0, DEVICE_JOYPAD) };
    assert!(unserialize(&active));
    assert_eq!(rumble_calls(), [ON, OFF, ON]);
}

#[test]
fn disconnecting_port_1_keeps_its_frontend_pak_bytes() {
    let mut core = Core::load(&pak_counter()).unwrap();
    for (port, pak) in core.save_ram()[PAKS]
        .chunks_exact_mut(PAK.len())
        .enumerate()
    {
        pak[0x7fe0] = 5 + port as u8;
    }
    // SAFETY: content is loaded.
    unsafe { retro_set_controller_port_device(0, DEVICE_NONE) };
    core.run(RUNS);
    let block_starts = |core: &mut Core| {
        core.save_ram()[PAKS]
            .chunks_exact(PAK.len())
            .map(|pak| pak[0x7fe0])
            .collect::<Vec<_>>()
    };
    assert_eq!(block_starts(&mut core), [5, 6, 7, 8]);
    // SAFETY: content is still loaded. Rerun the guest's Pak write after
    // reconnecting the original port.
    unsafe { retro_set_controller_port_device(0, DEVICE_JOYPAD) };
    core.reset();
    core.run(RUNS);
    assert_eq!(block_starts(&mut core), [6, 6, 7, 8]);
}

#[test]
fn auto_gives_a_game_without_a_save_the_first_card() {
    let mut core = load_with_pak(Some(c"auto"), &pak_counter());
    core.0.save_ram()[PAK_COUNTER] = 41;
    core.0.run(RUNS);
    assert_eq!(core.0.save_ram()[PAK_COUNTER], 42);

    // An explicit choice wins, and Auto finds the same card again.
    for (option, expected) in [(c"none", 42), (c"auto", 43), (c"rumble", 43), (c"auto", 44)] {
        PAK_OPTION.lock().unwrap()[0] = Some(option);
        core.0.reset();
        core.0.run(RUNS);
        assert_eq!(core.0.save_ram()[PAK_COUNTER], expected);
    }
}

#[test]
fn auto_warns_that_the_pak_slot_is_empty_before_giving_recovery_advice() {
    for extended in [true, false] {
        let mut core = load_with_pak(Some(c"auto"), &pak_counter());
        capture_state_notices(extended);
        core.0.save_ram()[PAK].fill(0);
        let original = core.0.save_ram().to_vec();
        core.0.run(RUNS);
        assert_eq!(core.0.save_ram(), original);

        let notices = take_state_notices();
        assert_eq!(notices.len(), if extended { 1 } else { 2 });
        assert_eq!(notices[0].details, Some((2, 0, 0)));
        if !extended {
            assert!(notices[1].details.is_none());
        }
        for Notification { text, .. } in notices {
            assert!(text.starts_with("Pak slot empty.  Back up your save."));
            assert!(text.contains("format"));
        }
    }
}

#[test]
fn auto_leaves_the_card_unmounted_and_intact_for_a_game_with_its_own_save() {
    let mut game = pak_counter();
    game[0x3c..0x40].copy_from_slice(b"ED\0\x10"); // libdragon's header for a 4 Kbit EEPROM
    let mut core = load_with_pak(Some(c"auto"), &game);
    core.0.save_ram()[PAK_COUNTER] = 41;
    core.0.run(RUNS);
    assert_eq!(core.0.save_ram()[PAK_COUNTER], 41);

    for (option, expected) in [(c"memory", 42), (c"auto", 42), (c"memory", 43)] {
        PAK_OPTION.lock().unwrap()[0] = Some(option);
        core.0.reset();
        core.0.run(RUNS);
        assert_eq!(core.0.save_ram()[PAK_COUNTER], expected);
    }
}

#[test]
fn an_empty_pak_slot_keeps_the_pak_region_for_a_later_controller_pak() {
    let mut core = load_with_pak(Some(c"none"), &pak_counter());
    core.0.save_ram()[PAK_COUNTER] = 5;
    core.0.run(RUNS);
    // No Pak: the guest's write goes nowhere, and the region is kept.
    assert_eq!(core.0.save_ram()[PAK_COUNTER], 5);
    PAK_OPTION.lock().unwrap()[0] = Some(c"memory");
    core.0.reset();
    core.0.run(RUNS);
    assert_eq!(core.0.save_ram()[PAK_COUNTER], 6);
    assert!(rumble_calls().is_empty());
}

#[cfg(not(feature = "rdp"))]
#[test]
fn a_halted_guest_does_not_keep_controller_1_vibrating() {
    // The guest starts the motor, runs past a field start, then submits RDP
    // work, which halts a core without a renderer.
    let core = load_with_pak(
        Some(c"rumble"),
        &build(Parts {
            count: false,
            fill: true,
            pak: false,
            rumble: true,
            ports: false,
            audio: false,
            replay: false,
        }),
    );
    core.0.run(2 * RUNS);
    assert_eq!(rumble_calls(), [ON, OFF]);
    // A reset clears the halt with the motor already stopped.
    core.0.reset();
    assert_eq!(rumble_calls(), [ON, OFF]);
    core.0.run(2 * RUNS);
    assert_eq!(rumble_calls(), [ON, OFF, ON, OFF]);
}

/// The rumble guest, driving controller 2's Pak.
fn rumbler_2() -> Vec<u8> {
    build_on(
        Parts {
            count: false,
            fill: false,
            pak: false,
            rumble: true,
            ports: false,
            audio: false,
            replay: false,
        },
        1,
    )
}

const ON_2: (c_uint, c_uint, u16) = (1, RUMBLE_STRONG, u16::MAX);
const OFF_2: (c_uint, c_uint, u16) = (1, RUMBLE_STRONG, 0);

#[test]
fn a_rumble_pak_in_controller_2_vibrates_that_controller() {
    let mut core = load_with_paks([None, Some(c"rumble"), None, None], &rumbler_2());
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON_2]);
    assert!(fresh_except(core.0.save_ram(), 0..0));
    // A reset stops the motor, and the guest starts it again.
    core.0.reset();
    assert_eq!(rumble_calls(), [ON_2, OFF_2]);
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON_2, OFF_2, ON_2]);
    // With no update support removal waits for reset.
    PAK_OPTION.lock().unwrap()[1] = Some(c"none");
    core.0.run(RUNS);
    assert_eq!(rumble_calls().len(), 3);
    core.0.reset();
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON_2, OFF_2, ON_2, OFF_2]);
    PAK_OPTION.lock().unwrap()[1] = Some(c"rumble");
    core.0.reset();
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON_2, OFF_2, ON_2, OFF_2, ON_2]);
    let _core = returns(core, retro_unload_game);
    assert_eq!(rumble_calls(), [ON_2, OFF_2, ON_2, OFF_2, ON_2, OFF_2]);
}

#[test]
fn deinit_stops_controller_2s_motor() {
    let core = load_with_paks([None, Some(c"rumble"), None, None], &rumbler_2());
    core.0.run(RUNS);
    assert_eq!(rumble_calls(), [ON_2]);
    let _core = returns(core, retro_deinit);
    assert_eq!(rumble_calls(), [ON_2, OFF_2]);
}

#[test]
fn a_rumble_pak_in_controller_1_leaves_controller_2_still() {
    // The guest drives controller 2, whose slot is empty by default.
    let core = load_with_pak(Some(c"rumble"), &rumbler_2());
    core.0.run(RUNS);
    assert!(rumble_calls().is_empty());
}

/// The Pak guest, counting in controller 2's Pak.
fn pak_counter_2() -> Vec<u8> {
    build_on(
        Parts {
            count: false,
            fill: false,
            pak: true,
            rumble: false,
            ports: false,
            audio: false,
            replay: false,
        },
        1,
    )
}

/// The byte the Pak guest counts in, in controller 2's Pak.
const PAK_2_COUNTER: usize = PAK_2.start + 0x7fe0;

#[test]
fn the_first_run_or_reset_adopts_frontend_sram_and_pak_together() {
    let parts = Parts {
        count: true,
        fill: false,
        pak: true,
        rumble: false,
        ports: false,
        audio: false,
        replay: false,
    };
    let roms = [build_on(parts, 0), build_on(parts, 1)];
    let controller_1 = [Some(c"memory"), Some(c"none"), None, None];
    let controller_2 = [Some(c"none"), Some(c"memory"), None, None];
    let both = [Some(c"memory"), Some(c"memory"), None, None];
    for (case, channel, at_load, after_load, reset) in [
        ("first run", 0, both, controller_2, false),
        ("first reset", 0, both, both, true),
        (
            "first reset inserts Pak 1",
            0,
            controller_2,
            controller_1,
            true,
        ),
        (
            "first reset inserts Pak 2",
            1,
            controller_1,
            controller_2,
            true,
        ),
    ] {
        let mut core = load_with_paks(at_load, &roms[channel]);
        let address = core.0.address();
        let mut file: Vec<u8> = (0..SAVE_MEMORY_BYTES).map(|i| (i % 251) as u8).collect();
        file[SRAM.start..][..4].copy_from_slice(&0x1234_56ffu32.to_le_bytes());
        file[PAK_COUNTER] = 41;
        file[PAK_2_COUNTER] = 97;
        core.0.save_ram().copy_from_slice(&file);

        // First run uses the choices at load. Reset uses the current choices,
        // even when it is called before any run.
        *PAK_OPTION.lock().unwrap() = after_load;
        if reset {
            core.0.reset();
            assert_eq!(core.0.address(), address, "{case}: save address at reset");
            assert!(
                core.0.save_ram() == file.as_slice(),
                "{case}: file changed at reset"
            );
        }
        core.0.run(RUNS);
        assert_eq!(core.0.address(), address, "{case}: save address after run");

        // The guest adds one to the SRAM word and rewrites one Pak block
        // with its first byte incremented and the remaining bytes zero.
        let (counter, next) = [(PAK_COUNTER, 42), (PAK_2_COUNTER, 98)][channel];
        let mut block = [0; 32];
        block[0] = next;
        assert_eq!(core.0.first_word(), 0x1234_5700, "{case}: SRAM word");
        let save = core.0.save_ram();
        assert_eq!(save[counter..][..32], block, "{case}: Pak block");
        file[SRAM.start..][..4].copy_from_slice(&0x1234_5700u32.to_le_bytes());
        file[counter..][..32].copy_from_slice(&block);
        assert!(
            save == file.as_slice(),
            "{case}: bytes outside the two writes changed"
        );
    }
}

#[test]
fn controller_2s_controller_pak_lives_in_the_second_pak_region() {
    // Without the option, controller 2 has no Pak and the region is kept.
    let mut core = load_with_pak(None, &pak_counter_2());
    core.0.run(RUNS);
    assert!(fresh_except(core.0.save_ram(), 0..0));
    drop(core);

    // A new Pak, kept across a reset.
    let paks = [None, Some(c"memory"), None, None];
    let mut core = load_with_paks(paks, &pak_counter_2());
    core.0.run(RUNS);
    assert_eq!(core.0.save_ram()[PAK_2_COUNTER], 1);
    assert!(fresh_except(
        core.0.save_ram(),
        PAK_2_COUNTER..PAK_2_COUNTER + 1
    ));
    core.0.reset();
    core.0.run(RUNS);
    assert_eq!(core.0.save_ram()[PAK_2_COUNTER], 2);
    drop(core);

    // A loaded file's second Pak is the one the guest reads, and the other
    // regions are kept as loaded.
    let mut core = load_with_paks(paks, &pak_counter_2());
    let file: Vec<u8> = (0..SAVE_MEMORY_BYTES).map(|i| (i % 251) as u8).collect();
    core.0.save_ram().copy_from_slice(&file);
    core.0.save_ram()[PAK_2_COUNTER] = 41;
    core.0.run(RUNS);
    let save = core.0.save_ram();
    assert_eq!(save[PAK_2_COUNTER], 42);
    assert!(
        save[PAK_2_COUNTER + 1..PAK_2.end]
            .iter()
            .all(|&byte| byte == 0)
    );
    assert_eq!(save[..PAK_2_COUNTER], file[..PAK_2_COUNTER]);
    assert_eq!(save[PAK_2.end..], file[PAK_2.end..]);

    // Taking it out keeps its region, and putting it back reads it again.
    PAK_OPTION.lock().unwrap()[1] = Some(c"none");
    core.0.reset();
    core.0.run(RUNS);
    assert_eq!(core.0.save_ram()[PAK_2_COUNTER], 42);
    PAK_OPTION.lock().unwrap()[1] = Some(c"memory");
    core.0.reset();
    core.0.run(RUNS);
    assert_eq!(core.0.save_ram()[PAK_2_COUNTER], 43);
}

#[test]
fn rumble_paks_in_controllers_3_and_4_vibrate_their_own_ports() {
    for port in [2, 3] {
        let rumble = build_on(
            Parts {
                count: false,
                fill: false,
                pak: false,
                rumble: true,
                ports: false,
                audio: false,
                replay: false,
            },
            port,
        );
        let mut paks = [None; 4];
        paks[port] = Some(c"rumble");
        let core = load_with_paks(paks, &rumble);
        core.0.run(RUNS);
        let (on, off) = (
            (port as c_uint, RUMBLE_STRONG, u16::MAX),
            (port as c_uint, RUMBLE_STRONG, 0),
        );
        assert_eq!(rumble_calls(), [on]);
        let _core = returns(core, retro_unload_game);
        assert_eq!(rumble_calls(), [on, off]);
    }
}

#[test]
fn controller_pak_regions_3_and_4_belong_to_controllers_3_and_4() {
    for port in [2, 3] {
        let counter = build_on(
            Parts {
                count: false,
                fill: false,
                pak: true,
                rumble: false,
                ports: false,
                audio: false,
                replay: false,
            },
            port,
        );
        let mut paks = [None; 4];
        paks[port] = Some(c"memory");
        let mut core = load_with_paks(paks, &counter);
        core.0.run(RUNS);
        let at = PAK.start + port * PAK.len() + 0x7fe0;
        assert_eq!(core.0.save_ram()[at], 1);
        assert!(fresh_except(core.0.save_ram(), at..at + 1));
    }
}

#[cfg(not(feature = "rdp"))]
#[test]
fn a_halted_guest_does_not_keep_controller_2_vibrating() {
    let core = load_with_paks(
        [None, Some(c"rumble"), None, None],
        &build_on(
            Parts {
                count: false,
                fill: true,
                pak: false,
                rumble: true,
                ports: false,
                audio: false,
                replay: false,
            },
            1,
        ),
    );
    core.0.run(2 * RUNS);
    assert_eq!(rumble_calls(), [ON_2, OFF_2]);
    // A changed choice at the reset after a halt applies.
    PAK_OPTION.lock().unwrap()[1] = Some(c"none");
    core.0.reset();
    core.0.run(2 * RUNS);
    assert_eq!(rumble_calls(), [ON_2, OFF_2]);
}

#[test]
fn an_unknown_pak_option_value_uses_the_legacy_fallback() {
    // Controller 1's fallback is a Controller Pak, which the guest counts in.
    let mut core = load_with_paks([Some(c"bogus"), None, None, None], &pak_counter());
    core.0.run(RUNS);
    assert_eq!(core.0.save_ram()[PAK_COUNTER], 1);
    drop(core);
    // Controller 2's is none, so its region is untouched.
    let mut core = load_with_paks([None, Some(c"bogus"), None, None], &pak_counter_2());
    core.0.run(RUNS);
    assert!(fresh_except(core.0.save_ram(), 0..0));
}

#[test]
fn the_transfer_option_puts_an_empty_transfer_pak_in_at_load() {
    // The guest writes no Controller Pak through an empty Transfer Pak, so
    // the counter that a Controller Pak would hold is never stored.
    let mut core = load_with_paks([Some(c"transfer"), None, None, None], &pak_counter());
    core.0.run(RUNS);
    assert!(fresh_except(core.0.save_ram(), 0..0));
    // SAFETY: the core is loaded.
    assert_eq!(unsafe { retro_get_memory_size(MEMORY_GAME_BOY_SAVE) }, 0);
}

fn port_poller() -> Vec<u8> {
    build(Parts {
        count: false,
        fill: false,
        pak: false,
        rumble: false,
        ports: true,
        audio: false,
        replay: false,
    })
}

/// The guest's copy of PIF RAM's first 32 bytes, in cartridge byte order.
fn polled(core: &mut Core) -> Vec<u8> {
    core.save_ram()[SRAM][..32]
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|word| u32::from_le_bytes(*word).to_be_bytes())
        .collect()
}

#[test]
fn the_core_offers_a_controller_and_none_in_each_port() {
    let _core = Core::load(&port_poller()).unwrap();
    let controller = ("N64 Controller".to_owned(), DEVICE_JOYPAD);
    let none = ("None".to_owned(), DEVICE_NONE);
    let types = PORT_TYPES.lock().unwrap().clone();
    assert_eq!(
        types,
        [
            vec![controller.clone(), none.clone()],
            vec![controller.clone(), none.clone()],
            vec![controller.clone(), none.clone()],
            vec![controller, none],
        ]
    );
    let ports: BTreeSet<_> = INPUT_NAMES
        .lock()
        .unwrap()
        .keys()
        .map(|key| key.0)
        .collect();
    assert_eq!(ports, BTreeSet::from([0, 1, 2, 3]));
}

#[test]
fn the_frontend_can_remap_each_c_button_on_every_port() {
    let _core = Core::load(&port_poller()).unwrap();
    let names = INPUT_NAMES.lock().unwrap().clone();
    for port in 0..4 {
        for (id, expected) in [
            (JOYPAD_X, c"C-Left"),
            (JOYPAD_A, c"C-Right"),
            (JOYPAD_R2, c"C-Down"),
            (JOYPAD_R3, c"C-Up"),
        ] {
            let key = (port, DEVICE_JOYPAD, 0, id);
            assert_eq!(names.get(&key).map(|s| s.as_c_str()), Some(expected));
        }
        for (axis, expected) in [(ANALOG_X, c"C Buttons X"), (ANALOG_Y, c"C Buttons Y")] {
            let key = (port, DEVICE_ANALOG, ANALOG_RIGHT, axis);
            assert_eq!(names.get(&key).map(|s| s.as_c_str()), Some(expected));
        }
    }
}

#[test]
fn input_handoff_takes_effect_during_poll_and_between_reads() {
    static FIRST_READS: Mutex<usize> = Mutex::new(0);
    unsafe extern "C" fn start_poll() {
        // SAFETY: replace the reader on every poll, including the first.
        unsafe {
            poll();
            retro_set_input_state(Some(first_read));
        }
    }
    unsafe extern "C" fn first_read(
        port: c_uint,
        device: c_uint,
        index: c_uint,
        id: c_uint,
    ) -> i16 {
        *FIRST_READS.lock().unwrap() += 1;
        // SAFETY: delegate this query and leave all subsequent reads to the new driver.
        unsafe {
            retro_set_input_state(Some(input));
            input(port, device, index, id)
        }
    }

    let mut core = Core::load(&port_poller()).unwrap();
    *HELD.lock().unwrap() = [1 << JOYPAD_START; 4];
    // SAFETY: the frontend initially supplies its reader only from the poll.
    unsafe {
        retro_set_input_state(None);
        retro_set_input_poll(Some(start_poll));
    }
    core.run(RUNS);
    let polls = *INPUT_POLLS.lock().unwrap();
    let first_reads = *FIRST_READS.lock().unwrap();
    assert_eq!(polls, RUNS);
    assert_eq!(first_reads, polls);
    // The guest recorded Start on all four controllers.
    for port in polled(&mut core).as_chunks::<8>().0 {
        assert_eq!(&port[4..], [0x10, 0, 0, 0]);
    }
}

#[test]
fn input_handoff_to_no_reader_leaves_connected_pads_neutral() {
    static READS: Mutex<usize> = Mutex::new(0);
    unsafe extern "C" fn withdraw(_: c_uint, _: c_uint, _: c_uint, _: c_uint) -> i16 {
        *READS.lock().unwrap() += 1;
        // SAFETY: the reader retires itself during the very first query.
        unsafe { retro_set_input_state(None) };
        0
    }
    let mut core = Core::load(&port_poller()).unwrap();
    // SAFETY: content is loaded and the frontend owns this registration.
    unsafe { retro_set_input_state(Some(withdraw)) };
    core.run(RUNS);
    let reads = *READS.lock().unwrap();
    assert_eq!(reads, 1);
    for port in polled(&mut core).as_chunks::<8>().0 {
        // No missing-device bit and no button or stick activity.
        assert_eq!(&port[2..], [4, 1, 0, 0, 0, 0]);
    }
}

#[test]
fn each_connected_port_reads_its_own_frontend_pad() {
    let mut core = Core::load_with(&port_poller(), || {
        *HELD.lock().unwrap() = [
            1 << JOYPAD_B,
            1 << JOYPAD_START,
            1 << JOYPAD_L,
            1 << JOYPAD_L,
        ];
    })
    .unwrap();
    // A frontend sets devices after loading. Port 3 is unplugged; any other
    // device id, subclassed or not, is a controller.
    // SAFETY: content is loaded.
    unsafe {
        retro_set_controller_port_device(2, DEVICE_NONE);
        retro_set_controller_port_device(3, DEVICE_JOYPAD | 1 << 8);
    }
    core.run(RUNS);
    *HELD.lock().unwrap() = [0; 4];
    let read = *READ_PORTS.lock().unwrap();
    assert_eq!(read, [true, true, false, true]);
    let reply = polled(&mut core);
    // Per port: NOP, then TX 1, RX 4 (bit 7 set for No Device), the poll
    // command, and the reply. libretro B is N64 A (0x8000), Start is 0x1000
    // and L is 0x0020.
    assert_eq!(
        reply,
        [
            0xff, 1, 4, 1, 0x80, 0, 0, 0, // port 1
            0xff, 1, 4, 1, 0x10, 0, 0, 0, // port 2
            0xff, 1, 0x84, 1, 0xff, 0xff, 0xff, 0xff, // port 3: none, buffer kept
            0xff, 1, 4, 1, 0, 0x20, 0, 0, // port 4: L
        ]
    );
}

#[test]
fn a_controller_can_hold_opposite_c_buttons() {
    // RetroPad IDs from libretro.h. Press both horizontal buttons for a
    // Controller Pak load, both vertical buttons and two distinct diagonals.
    let mut core = Core::load_with(&port_poller(), || {
        *HELD.lock().unwrap() = [
            (1 << JOYPAD_X) | (1 << JOYPAD_A),
            (1 << JOYPAD_R2) | (1 << JOYPAD_R3),
            (1 << JOYPAD_B) | (1 << JOYPAD_X) | (1 << JOYPAD_R3),
            (1 << JOYPAD_L) | (1 << JOYPAD_A) | (1 << JOYPAD_R2),
        ];
    })
    .unwrap();
    core.run(RUNS);
    // Joybus replies in the guest's SRAM. The C nibble is U, D, L, R.
    assert_eq!(
        polled(&mut core),
        [
            0xff, 1, 4, 1, 0, 3, 0, 0, // C-Left + C-Right
            0xff, 1, 4, 1, 0, 12, 0, 0, // C-Up + C-Down
            0xff, 1, 4, 1, 0x80, 10, 0, 0, // A + C-Up + C-Left
            0xff, 1, 4, 1, 0, 0x25, 0, 0, // L + C-Down + C-Right
        ]
    );
}

#[test]
fn cartridge_polls_see_shaped_sticks_on_all_four_ports() {
    let mut core = Core::load_with(&port_poller(), || {
        *LEFT_STICKS.lock().unwrap() = [
            [i16::MAX, i16::MIN],
            [i16::MIN, 0],
            [2048, -1024],
            [0, i16::MAX],
        ];
    })
    .unwrap();
    core.run(RUNS);

    // The cartridge range in pinch64-player/README.md specifies an 85-unit
    // circular gate (about 60 on each diagonal axis) and a 12-unit resting zone.
    // The guest saves the actual Joybus replies: buttons, then signed X/Y
    // bytes with positive Y pointing up, opposite to the RetroPad Y axis.
    assert_eq!(
        polled(&mut core),
        [
            0xff, 1, 4, 1, 0, 0, 60, 60, // port 1: full up-right
            0xff, 1, 4, 1, 0, 0, 0xab, 0, // port 2: X = -85
            0xff, 1, 4, 1, 0, 0, 0, 0, // port 3: resting zone
            0xff, 1, 4, 1, 0, 0, 0, 0xab, // port 4: Y = -85
        ]
    );
}

#[test]
fn frontend_dead_zone_keeps_small_inputs_and_the_n64_gate() {
    let mut core = PakCore(
        Core::load_with(&port_poller(), || {
            *STICK_OPTION.lock().unwrap() = Some(c"frontend");
            *LEFT_STICKS.lock().unwrap() = [
                [8 << 8, 0],
                [0, 12 << 8],
                [i16::MIN, 0],
                [i16::MAX, i16::MIN],
            ];
        })
        .unwrap(),
    );
    core.0.run(RUNS);
    // Scale 8 and -12 by 85/127. Diagonal coordinates are 85/sqrt(2).
    let reply = polled(&mut core.0);
    assert_eq!(&reply[6..8], &[5, 0]);
    assert_eq!(&reply[14..16], &[0, 0xf8]);
    assert_eq!(&reply[22..24], &[0xab, 0]);
    assert_eq!(&reply[30..32], &[60, 60]);

    // Reset re-reads even without an update. Only the exact value opts in.
    *STICK_OPTION.lock().unwrap() = Some(c"Frontend");
    *OPTION_UPDATE.lock().unwrap() = Some(false);
    core.0.reset();
    core.0.run(RUNS);
    let reply = polled(&mut core.0);
    assert_eq!(&reply[6..8], &[0, 0]);
    assert_eq!(&reply[14..16], &[0, 0]);
}

#[test]
fn a_shared_option_update_changes_stick_travel_before_the_first_guest_poll() {
    let mut core = PakCore(
        Core::load_with(&port_poller(), || {
            *STICK_OPTION.lock().unwrap() = Some(c"standard");
            LEFT_STICKS.lock().unwrap()[0] = [12 << 8, 0];
        })
        .unwrap(),
    );
    *STICK_OPTION.lock().unwrap() = Some(c"frontend");
    change_option(0, c"none");
    core.0.run(RUNS);
    assert_eq!(*OPTION_UPDATE.lock().unwrap(), Some(false));
    assert_eq!(&polled(&mut core.0)[6..8], &[8, 0]);
}

#[test]
fn every_port_has_a_controller_until_the_frontend_says_otherwise() {
    {
        let _core = Core::load(&port_poller()).unwrap();
        // SAFETY: content is loaded.
        unsafe { retro_set_controller_port_device(1, DEVICE_NONE) };
    }
    // A new instance starts with every port connected again.
    let mut core = Core::load(&port_poller()).unwrap();
    core.run(RUNS);
    let reply = polled(&mut core);
    for port in 0..4 {
        assert_eq!(reply[port * 8 + 2], 4, "port {}", port + 1);
    }
    // Port 1 can be unplugged. Port numbers past 4 change nothing.
    // SAFETY: content is loaded.
    unsafe {
        retro_set_controller_port_device(0, DEVICE_NONE);
        retro_set_controller_port_device(4, DEVICE_NONE);
    }
    *READ_PORTS.lock().unwrap() = [false; 4];
    *HELD.lock().unwrap() = [1 << JOYPAD_B, 0, 0, 1 << JOYPAD_START];
    core.reset();
    core.run(RUNS);
    *HELD.lock().unwrap() = [0; 4];
    let reply = polled(&mut core);
    assert_eq!(reply[..8], [0xff, 1, 0x84, 1, 0xff, 0xff, 0xff, 0xff]);
    assert_eq!(reply[8..16], [0xff, 1, 4, 1, 0, 0, 0, 0]);
    assert_eq!(reply[28], 0x10);
    assert_eq!(*READ_PORTS.lock().unwrap(), [false, true, true, true]);

    for port in 1..4 {
        // SAFETY: content is still loaded.
        unsafe { retro_set_controller_port_device(port, DEVICE_NONE) };
    }
    *READ_PORTS.lock().unwrap() = [false; 4];
    core.reset();
    core.run(RUNS);
    let absent = [0xff, 1, 0x84, 1, 0xff, 0xff, 0xff, 0xff];
    assert_eq!(polled(&mut core), absent.repeat(4));
    assert_eq!(*READ_PORTS.lock().unwrap(), [false; 4]);
}

#[test]
fn cartridge_av_info_tracks_content_and_region() {
    // N64brew ROM Header (rev. 5943): destination at 0x3e, P for Europe
    // and E for North America. The two cartridges have the same guest code.
    let ntsc = counter();
    let mut pal = ntsc.clone();
    pal[0x3e] = b'P';
    let core = Core::load(&pal).unwrap();
    let check_av = |region, fps, sample_rate, max_height| {
        // SAFETY: this test holds the core's turn.
        assert_eq!(unsafe { retro_get_region() }, region);
        let info = core.av_info();
        assert_eq!((info.base_width, info.base_height), (320, 240));
        assert_eq!((info.max_width, info.max_height), (640, max_height));
        assert_eq!(info.fps, fps);
        assert_eq!(info.sample_rate, sample_rate);
    };
    // The VI mode can differ from the cartridge region.
    let cartridge_height = if cfg!(feature = "rdp") { 576 } else { 480 };
    // Nominal PAL as reported by Mupen64Plus-Next's `vi_controller.c`
    // at 8623e490; cartridge audio is fixed at 48 kHz.
    check_av(REGION_PAL, 50.0, 48_000.0, cartridge_height);
    core.run(RUNS);
    assert_eq!(FRAMES.lock().unwrap().len(), RUNS);
    assert!(take_av_announcements().is_empty());
    check_av(REGION_PAL, 50.0, 48_000.0, cartridge_height);
    core.reset();
    check_av(REGION_PAL, 50.0, 48_000.0, cartridge_height);

    // Preserve Pinch64's existing NTSC profile: 3094 clocks per line,
    // 263 lines per field, and a 48,681,818 Hz clock.
    let ntsc_fps = 48_681_818.0 / (3_094.0 * 263.0);
    // SAFETY: PAL content is loaded and this test holds the core's turn.
    unsafe { retro_unload_game() };
    check_av(REGION_NTSC, ntsc_fps, 32_000.0, 480);
    assert!(core.load_content(None, &ntsc));
    check_av(REGION_NTSC, ntsc_fps, 48_000.0, cartridge_height);
}

#[test]
fn mpal_uses_the_sixty_hz_region_and_tracks_guest_programming() {
    let mut rom = interlaced_pal();
    rom[0x3e] = b'B';
    let core = Core::load(&rom).unwrap();
    // SAFETY: loaded content and exclusive core turn.
    assert_eq!(unsafe { retro_get_region() }, REGION_NTSC);
    assert_eq!(core.av_info().sample_rate, 48_000.0);
    assert_eq!(core.av_info().fps, 486_283_160.0 / 8_126_778.0);
    core.run(10);
    assert_eq!(core.av_info().fps, 486_283_160.0 / 8_121_824.0);
}

fn interlaced_pal() -> Vec<u8> {
    let mut code = vec![0x3c08_a440]; // lui t0, VI
    for (offset, value) in [
        (0x18, 524),         // V_SYNC: 263 lines in one parity, 262 in the other
        (0x1c, 0x0016_0c15), // H_SYNC: pattern 10110 and 3094 ordinary clocks
        (0x20, 0x0c27_0c0f), // H_SYNC_LEAP: 3111 or 3087 clocks on line one
        (0x28, 0x0025_01ff), // V_VIDEO: active start on line 18
        (0x00, 0x42),        // CONTROL: interlaced 16-bit output
    ] {
        code.extend(store(offset, value));
    }
    code.extend([0x1000_ffff, 0]); // idle
    let mut rom = compatibility_rom(code, false);
    rom[0x3e] = b'P';
    rom
}

// The PAL video clock divided by the mean field length. Over ten fields,
// five parity pairs each have 523 ordinary lines, with six long leap lines
// and four short ones in total.
const INTERLACED_PAL_FPS: f64 =
    10.0 * 49_656_530.0 / (5.0 * 523.0 * 3094.0 + 6.0 * 3111.0 + 4.0 * 3087.0);

#[test]
fn cartridge_vi_cadence_settles_and_is_visible_during_the_callback() {
    let core = Core::load(&interlaced_pal()).unwrap();
    *RESTARTED_FRAMES.lock().unwrap() = 0;
    let nominal = core.av_info();
    assert_eq!((nominal.fps, nominal.sample_rate), (50.0, 48_000.0));
    // The guest plays nothing, so each run passes a field of silence.
    let silence = || *AUDIO_BATCHES.lock().unwrap().last().unwrap();

    core.run(9);
    assert_eq!(silence(), 960);
    assert!(take_av_announcements().is_empty());
    core.reset();
    core.run(9);
    assert!(take_av_announcements().is_empty());
    assert_eq!(core.av_info(), nominal);

    let expected = AvInfo {
        fps: INTERLACED_PAL_FPS,
        ..nominal
    };
    core.run(1);
    assert_eq!(take_av_announcements(), [(expected, expected)]);
    assert_eq!(*RESTARTED_FRAMES.lock().unwrap(), 1);
    assert_eq!(core.av_info(), expected);

    core.reset();
    assert_eq!(core.av_info(), expected);
    core.run(10);
    assert!(take_av_announcements().is_empty());
    assert_eq!(silence(), 785); // 48,000 / 61.14

    // SAFETY: this test holds the core's turn and content is loaded.
    unsafe { retro_unload_game() };
    let unloaded = core.av_info();
    assert_eq!(unloaded.fps, 48_681_818.0 / (3_094.0 * 263.0));
    assert_eq!(unloaded.sample_rate, 32_000.0);
}

#[test]
fn cartridge_vi_cadence_refusal_restores_timing_without_retrying() {
    let core = Core::load_with(&interlaced_pal(), || {
        *ACCEPT_AV_INFO.lock().unwrap() = false
    })
    .unwrap();
    let nominal = core.av_info();
    let expected = AvInfo {
        fps: INTERLACED_PAL_FPS,
        ..nominal
    };
    core.run(10);
    assert_eq!(take_av_announcements(), [(expected, expected)]);
    assert_eq!(core.av_info(), nominal);

    core.run(10);
    assert!(take_av_announcements().is_empty());
    assert_eq!(core.av_info(), nominal);
}

#[test]
fn environment_handoff_during_poll_precedes_the_audio_rate_proposal() {
    unsafe extern "C" fn withdraw() {
        // SAFETY: the frontend retires its environment before the guest runs.
        unsafe { retro_set_environment(None) };
    }
    let program = include_bytes!("../../../cases/m1-input-video-audio/program.bin");
    let core = Core::load(program).unwrap();
    // SAFETY: content is loaded and the callback has the poll signature.
    unsafe { retro_set_input_poll(Some(withdraw)) };
    core.run(1);
    assert!(!AUDIO.lock().unwrap().is_empty());
    assert!(take_av_announcements().is_empty());
    assert_eq!(FRAMES.lock().unwrap().len(), 1);
}

#[test]
fn partial_audio_handoff_delivers_the_remaining_pcm_and_video_to_the_new_drivers() {
    static OFFERED: Mutex<usize> = Mutex::new(0);
    unsafe extern "C" fn prefix(data: *const i16, frames: usize) -> usize {
        *OFFERED.lock().unwrap() = frames;
        // SAFETY: consume up to the first polarity change, then replace both drivers.
        unsafe {
            let taken = audio(data, frames.min(32));
            retro_set_audio_sample_batch(Some(audio));
            retro_set_video_refresh(Some(video));
            taken
        }
    }
    let program = include_bytes!("../../../cases/m1-input-video-audio/program.bin");
    let core = Core::load(program).unwrap();
    *RESTARTED_FRAMES.lock().unwrap() = 0;
    // SAFETY: the first rate announcement installs restarted_video, then
    // the audio callback replaces it again before the first frame.
    unsafe { retro_set_audio_sample_batch(Some(prefix)) };
    core.run(1);
    assert_eq!(take_av_announcements().len(), 1);
    let batches = AUDIO_BATCHES.lock().unwrap().clone();
    let pcm = AUDIO.lock().unwrap().clone();
    let offered = *OFFERED.lock().unwrap();
    assert!(offered > 64);
    assert_eq!(batches, [32, offered - 32]);
    assert_eq!(pcm.len(), offered);
    // See the M1 diagnostic's square wave and channel order.
    for (i, pair) in pcm.iter().enumerate() {
        let sign = if i % 64 < 32 { 1 } else { -1 };
        assert_eq!(*pair, [sign * 4096, sign * 2048]);
    }
    let retired = *RESTARTED_FRAMES.lock().unwrap();
    assert_eq!(retired, 0);
    assert_eq!(FRAMES.lock().unwrap().len(), 1);
}

#[test]
fn partial_audio_handoff_can_withdraw_delivery_immediately() {
    unsafe extern "C" fn withdraw(data: *const i16, frames: usize) -> usize {
        // SAFETY: take one stereo pair, then withdraw without another batch.
        unsafe {
            retro_set_audio_sample_batch(None);
            audio(data, frames.min(1))
        }
    }
    let program = include_bytes!("../../../cases/m1-input-video-audio/program.bin");
    let core = Core::load(program).unwrap();
    // SAFETY: the frontend supplies a valid batch callback.
    unsafe { retro_set_audio_sample_batch(Some(withdraw)) };
    core.run(2);
    let frames = AUDIO.lock().unwrap().len();
    assert_eq!(frames, 1);
}

#[test]
fn cartridge_audio_reaches_the_frontend_at_one_fixed_rate() {
    let parts = Parts {
        count: false,
        fill: false,
        pak: false,
        rumble: false,
        ports: false,
        audio: true,
        replay: false,
    };
    // The shorter buffer exposes a lost frame when the second rate
    // inherits a distance measured in frames at the first rate.
    for frames in [AUDIO_FRAMES, 62] {
        let rom = build_guest(parts, 0, frames, false);
        let core = Core::load(&rom).unwrap();
        assert_eq!(core.av_info().sample_rate, 48_000.0);
        core.run(RUNS);
        assert!(take_av_announcements().is_empty());
        let runs = played(&core);
        // A frontend paces runs by their audio, so silent ones have some too.
        assert_eq!(runs.len(), RUNS);
        assert!(runs.contains(&None));
        let pcm: Vec<_> = runs.into_iter().flatten().flatten().collect();
        // Both batches share one 48 kHz clock starting at sample zero.
        let clocks = u64::from(frames) * (1523 + 2208);
        assert_eq!(pcm.len() as u64, (clocks * 48_000).div_ceil(48_681_818));
        // The left channel stays constant across the change after the
        // first frames rise from the resampler's initial silence.
        assert!(pcm[8..].iter().all(|frame| frame[0] == 0x1000), "{pcm:?}");
    }
}

#[test]
fn repeated_state_loads_continue_the_uninterrupted_audio_stream() {
    let parts = Parts {
        count: false,
        fill: false,
        pak: false,
        rumble: false,
        ports: false,
        audio: true,
        replay: false,
    };
    // Both buffers span fields, so the checkpoint splits live PCM.
    let rom = build_guest(parts, 0, 2048, false);
    let core = Core::load(&rom).unwrap();
    for _ in 0..RUNS {
        core.run(1);
        if played(&core).last().unwrap().is_some() {
            break;
        }
    }
    assert!(played(&core).last().unwrap().is_some());
    let next_batch = || {
        AUDIO.lock().unwrap().clear();
        AUDIO_BATCHES.lock().unwrap().clear();
        core.run(1);
        let mut runs = played(&core);
        assert_eq!(runs.len(), 1);
        runs.pop().unwrap().expect("expected live PCM")
    };
    let state = serialize();
    let expected = next_batch();
    let mut damaged = state.clone();
    let start = b"pinch64/libretro/audio/v1\0".len();
    damaged[start + 20] ^= 1; // A valid sample value with a stale checksum.
    let live = serialize();
    assert!(!unserialize(&damaged));
    damaged.copy_from_slice(&state);
    damaged[start - 2] = b'2';
    assert!(!unserialize(&damaged));
    assert!(!unserialize(&state[..start + 1]));
    assert_eq!(serialize(), live);
    for _ in 0..3 {
        assert!(unserialize(&state));
        let actual = next_batch();
        assert_eq!(actual.len(), expected.len());
        assert_eq!(actual.iter().zip(&expected).position(|(a, b)| a != b), None);
    }
    // A state from before the audio prefix still restores the machine,
    // but starts interpolation from silence.
    let legacy = state.strip_prefix(b"pinch64/libretro/audio/v1\0").unwrap();
    assert!(unserialize(&legacy[40..]));
    let restarted = next_batch();
    assert_eq!(restarted[0], [0, 0]);
    assert_ne!(expected[0], restarted[0]);
}

#[test]
fn audio_after_a_guest_gap_starts_afresh() {
    let rom = build(Parts {
        count: false,
        fill: false,
        pak: false,
        rumble: false,
        ports: false,
        audio: true,
        replay: true,
    });
    let core = Core::load(&rom).unwrap();
    core.run(10);
    let runs = played(&core);
    assert_eq!(runs.len(), 10);
    let start = runs.iter().position(Option::is_some).unwrap();
    let end = runs.iter().rposition(Option::is_some).unwrap();
    assert!(
        runs[start..end].contains(&None),
        "no silent field between the plays: {runs:?}"
    );
    // The two-rate play (it may span requests), a silent field, then the
    // replay in the last batch.
    let replay = runs[end].as_deref().unwrap();
    let pcm: Vec<_> = runs[..end].iter().flatten().flatten().copied().collect();
    let two_rates = 64.0 * 48_000.0 * (1523.0 + 2208.0) / 48_681_818.0;
    assert!((pcm.len() as f64 - two_rates).abs() <= 2.0, "{runs:?}");
    // 64 frames at 48,681,818 / 1523 Hz scaled to 48 kHz: 96.1 frames.
    let expected = 64.0 * 48_000.0 * 1523.0 / 48_681_818.0;
    assert!(
        (replay.len() as f64 - expected).abs() <= 2.0,
        "{} frames, expected about {expected}",
        replay.len()
    );
    // After the gap the stream rises from silence again, as at the start:
    // no frames from before the gap are interpolated into it.
    assert_eq!(replay[0], [0, 0], "{replay:?}");
    assert_eq!(pcm[0], [0, 0]);
    assert!(
        replay[8..].iter().all(|frame| frame[0] == 0x1000),
        "{replay:?}"
    );
}

#[test]
fn declined_audio_drops_only_that_runs_pcm() {
    let rom = build_guest(
        Parts {
            count: false,
            fill: false,
            pak: false,
            rumble: false,
            ports: false,
            audio: true,
            replay: false,
        },
        0,
        1024, // Play across several fields, with a rate change in flight.
        false,
    );
    let reference: Vec<_> = {
        let core = Core::load(&rom).unwrap();
        // The frontend leaves the query unsupported for the reference run.
        let pcm = (0..2 * RUNS)
            .map(|_| {
                core.run(1);
                std::mem::take(&mut *AUDIO.lock().unwrap())
            })
            .collect();
        assert_eq!(FRAMES.lock().unwrap().len(), 2 * RUNS);
        pcm
    };
    // Mute a field between two points on the uninterrupted guest stream.
    let muted = reference
        .windows(3)
        .position(|runs| {
            runs.iter()
                .all(|pcm| pcm.iter().any(|frame| *frame != [0, 0]))
        })
        .expect("the guest plays across three consecutive runs")
        + 1;
    let core = Core::load(&rom).unwrap();
    for (run, expected) in reference.into_iter().enumerate() {
        let enabled = if run == muted {
            Some(AV_VIDEO)
        } else if run == muted + 1 {
            Some(AV_AUDIO)
        } else {
            None
        };
        *AUDIO_VIDEO_ENABLE.lock().unwrap() = enabled;
        let before = FRAMES.lock().unwrap().len();
        AUDIO_BATCHES.lock().unwrap().clear();
        core.run(1);
        assert_eq!(*AUDIO_VIDEO_QUERIES.lock().unwrap(), run + 1);
        assert_eq!(
            FRAMES.lock().unwrap().len() - before,
            usize::from(enabled != Some(AV_AUDIO)),
        );
        let pcm = std::mem::take(&mut *AUDIO.lock().unwrap());
        if run == muted {
            assert!(AUDIO_BATCHES.lock().unwrap().is_empty());
            assert!(pcm.is_empty());
        } else {
            assert!(pcm == expected, "stereo PCM differs on run {}", run + 1);
        }
    }
}

#[test]
fn declined_audio_and_video_keep_input_and_save_progress() {
    let rom = build(Parts {
        count: false,
        fill: false,
        pak: false,
        rumble: false,
        ports: true,
        audio: true,
        replay: false,
    });
    let mut core = Core::load_with(&rom, || {
        *AUDIO_VIDEO_ENABLE.lock().unwrap() = Some(0);
        *HELD.lock().unwrap() = [1 << JOYPAD_B, 0, 0, 1 << JOYPAD_START];
    })
    .unwrap();
    let sentinel = 0x1234_5678u32.to_le_bytes();
    core.save_ram()[SRAM][32..36].copy_from_slice(&sentinel);
    core.run(RUNS);
    assert!(FRAMES.lock().unwrap().is_empty());
    assert!(AUDIO_BATCHES.lock().unwrap().is_empty());
    assert_eq!(*INPUT_POLLS.lock().unwrap(), RUNS);
    assert_eq!(*READ_PORTS.lock().unwrap(), [true; 4]);
    assert_eq!(
        polled(&mut core),
        [
            0xff, 1, 4, 1, 0x80, 0, 0, 0, // port 1: N64 A
            0xff, 1, 4, 1, 0, 0, 0, 0, // port 2
            0xff, 1, 4, 1, 0, 0, 0, 0, // port 3
            0xff, 1, 4, 1, 0x10, 0, 0, 0, // port 4: Start
        ]
    );
    assert_eq!(core.save_ram()[SRAM][32..36], sentinel);

    *AUDIO_VIDEO_ENABLE.lock().unwrap() = Some(AV_AUDIO | AV_VIDEO);
    core.run(1);
    assert_eq!(FRAMES.lock().unwrap().len(), 1);
    assert_eq!(played(&core), [None]);
}

// The Transfer Pak subsystem.

const SUBSYSTEM_TRANSFER_PAK: c_uint = 1;
const MEMORY_GAME_BOY_SAVE: c_uint = 0x100;
const GB_RAM_BYTES: usize = 0x2000;
const GB_FRAMES: u32 = 0x1000;

fn tpak_write(port: usize, address: u16, fill: u8) -> Vec<u32> {
    let mut packet = [fill; 37];
    let [high, low] = checksummed(address);
    packet[..5].copy_from_slice(&[35, 1, 3, high, low]);
    pif_frame(port, &packet, 1)
}

/// A guest that adds one to the first byte of its Game Boy cartridge's RAM
/// through controller 1's Transfer Pak, after powering it, selecting bank 0,
/// entering access mode, enabling the MBC's RAM and selecting bank 2 (window
/// 0xE000 is Game Boy 0xA000), then idles.
fn game_boy_counter() -> Vec<u8> {
    game_boy_counter_on(0)
}

/// [`game_boy_counter`] through the Transfer Pak of controller `port + 1`.
fn game_boy_counter_on(port: usize) -> Vec<u8> {
    let frame = |index: u32| GB_FRAMES + 0x40 * index;
    let write = frame(7);
    let mut code = Vec::new();
    for index in 0..7 {
        code.extend(pif_exchange(frame(index)));
    }
    code.extend([
        0x3c0d_a000,                                 // t5 = uncached RDRAM
        0x91ae_0000 | (PIF_REPLY + port as u32 + 5), // lbu t6, the block's first byte
        0x25ce_0001,                                 // addiu t6, t6, 1
        0xa1ae_0000 | (write + port as u32 + 5),     // sb t6, into the write frame
    ]);
    code.extend(pif_exchange(write));
    code.extend([0x1000_ffff, 0]); // idle
    assert!(0x400 + 4 * code.len() as u32 <= PIF_REPLY);
    code.resize(((GB_FRAMES - 0x400) / 4) as usize, 0);
    code.extend(pif_frame(port, &[1, 3, 0], 3));
    code.extend(tpak_write(port, 0x8000, 0x84)); // power
    code.extend(tpak_write(port, 0xa000, 0)); // bank 0
    code.extend(tpak_write(port, 0xb000, 1)); // access mode
    code.extend(tpak_write(port, 0xc000, 0x0a)); // Game Boy 0x0000: RAM enable
    code.extend(tpak_write(port, 0xa000, 2)); // bank 2
    let [high, low] = checksummed(0xe000);
    code.extend(pif_frame(port, &[3, 33, 2, high, low], 33));
    code.extend(tpak_write(port, 0xe000, 0));
    // An SRAM board too, so the first run also cold-boots for the N64 save.
    compatibility_rom(code, true)
}

/// A 32 KiB Game Boy image: MBC3 with a timer, 8 KiB of RAM and a battery.
fn game_boy_rom() -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    rom[0x147] = 0x10;
    rom[0x149] = 2;
    rom
}

/// A clock footer in the shared BGB/SameBoy layout, without its write time.
fn clock_registers(registers: [u8; 5]) -> Vec<u8> {
    [registers, registers]
        .concat()
        .into_iter()
        .flat_map(|register| u32::from(register).to_le_bytes())
        .collect()
}

impl Core {
    /// Load the Transfer Pak subsystem with these N64 and Game Boy images.
    fn load_transfer_pak(n64: &[u8], game_boy: &[u8]) -> Option<Self> {
        Self::load_transfer_pak_with_protection(n64, game_boy, None)
    }

    fn load_transfer_pak_with_protection(
        n64: &[u8],
        game_boy: &[u8],
        protect: Option<&'static std::ffi::CStr>,
    ) -> Option<Self> {
        Self::load_transfer_pak_with(n64, game_boy, || {
            *PROTECT_OPTION.lock().unwrap() = protect;
        })
    }

    /// Load the Transfer Pak subsystem after `configure` sets options on
    /// top of the defaults.
    fn load_transfer_pak_with(
        n64: &[u8],
        game_boy: &[u8],
        configure: impl FnOnce(),
    ) -> Option<Self> {
        Self::load_transfer_paks(n64, &[game_boy], SUBSYSTEM_TRANSFER_PAK, configure)
    }

    /// Load subsystem `kind` with an N64 image and Game Boy images for
    /// controllers 1 onward, after `configure` sets options.
    fn load_transfer_paks(
        n64: &[u8],
        game_boys: &[&[u8]],
        kind: c_uint,
        configure: impl FnOnce(),
    ) -> Option<Self> {
        Self::load_named_transfer_paks(n64, game_boys, &[], kind, configure)
    }

    /// [`Core::load_transfer_paks`] with paths for the first Game Boy images.
    fn load_named_transfer_paks(
        n64: &[u8],
        game_boys: &[&[u8]],
        paths: &[&std::ffi::CStr],
        kind: c_uint,
        configure: impl FnOnce(),
    ) -> Option<Self> {
        let turn = INSTANCE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *HELD.lock().unwrap() = [0; 4];
        *LEFT_STICKS.lock().unwrap() = [[0; 2]; 4];
        *EXPANSION_OPTION.lock().unwrap() = None;
        *STICK_OPTION.lock().unwrap() = None;
        *EEPROM_OPTION.lock().unwrap() = None;
        *OPTION_UPDATE.lock().unwrap() = None;
        *PAK_OPTION.lock().unwrap() = [None; 4];
        *PROTECT_OPTION.lock().unwrap() = None;
        *VOICE_OPTION.lock().unwrap() = None;
        *MOUSE_OPTION.lock().unwrap() = None;
        *BIO_OPTION.lock().unwrap() = None;
        *DEBUG_OPTION.lock().unwrap() = None;
        *GAMESHARK_OPTION.lock().unwrap() = None;
        configure();
        *AUDIO_VIDEO_ENABLE.lock().unwrap() = None;
        *ACCEPT_AV_INFO.lock().unwrap() = true;
        *MESSAGES.lock().unwrap() = None;
        SUBSYSTEMS.lock().unwrap().clear();
        // SAFETY: the callbacks keep libretro's signatures.
        unsafe {
            retro_set_environment(Some(environment));
            retro_set_video_refresh(Some(video));
            retro_set_audio_sample_batch(Some(audio));
            retro_set_input_poll(Some(poll));
            retro_set_input_state(Some(input));
            retro_init();
        }
        let paths = std::iter::once(None).chain(paths.iter().map(Some));
        let info: Vec<GameInfo> = std::iter::once(n64)
            .chain(game_boys.iter().copied())
            .zip(paths.chain(std::iter::repeat(None)))
            .map(|(content, path)| GameInfo {
                path: path.map_or(std::ptr::null(), |path| path.as_ptr()),
                data: content.as_ptr().cast(),
                size: content.len(),
                meta: std::ptr::null(),
            })
            .collect();
        // SAFETY: the core is initialized; `info` and its data outlive the call.
        let loaded = unsafe { retro_load_game_special(kind, info.as_ptr(), info.len()) };
        if !loaded {
            // SAFETY: as above.
            unsafe { retro_deinit() };
            return None;
        }
        Some(Self { _turn: turn })
    }

    /// The Game Boy save memory, as a frontend reads and loads it.
    fn game_boy_save(&mut self) -> &mut [u8] {
        self.game_boy_save_of(0)
    }

    /// The save memory of controller `port + 1`'s Game Boy cartridge.
    fn game_boy_save_of(&mut self, port: usize) -> &mut [u8] {
        let id = MEMORY_GAME_BOY_SAVE + port as c_uint;
        // SAFETY: as for `save_ram`.
        unsafe {
            let size = retro_get_memory_size(id);
            let data = retro_get_memory_data(id);
            assert!(!data.is_null() && size != 0);
            std::slice::from_raw_parts_mut(data.cast::<u8>(), size)
        }
    }
}

/// The expected subsystem with Transfer Paks in controllers 1 to `paks`.
fn transfer_paks(paks: usize) -> DeclaredSubsystem {
    let n64 = (
        "N64 Cartridge".to_owned(),
        "n64|v64|z64".to_owned(),
        true,
        vec![
            ("srm".to_owned(), MEMORY_SAVE_RAM),
            ("rtc".to_owned(), MEMORY_RTC),
        ],
    );
    let game_boys = (0..paks).map(|port| {
        (
            format!("Game Boy Cartridge (Controller {})", port + 1),
            "gb|gbc".to_owned(),
            true,
            vec![("sav".to_owned(), MEMORY_GAME_BOY_SAVE + port as c_uint)],
        )
    });
    (
        format!("N64 Transfer Paks (Controllers 1-{paks})"),
        format!("transferpak{paks}"),
        [0, 0, 4, 5, 6][paks],
        std::iter::once(n64).chain(game_boys).collect(),
    )
}

#[test]
fn each_transfer_pak_keeps_its_own_game_boy_save() {
    let roms = [game_boy_rom(), game_boy_rom()];
    let mut core =
        Core::load_transfer_paks(&game_boy_counter_on(1), &[&roms[0], &roms[1]], 4, || {}).unwrap();
    core.game_boy_save_of(0)[0] = 9;
    core.game_boy_save_of(1)[0] = 5;
    // Only controllers 1 and 2 hold one.
    // SAFETY: the core is loaded.
    assert_eq!(
        unsafe { retro_get_memory_size(MEMORY_GAME_BOY_SAVE + 2) },
        0
    );
    core.run(RUNS);
    assert_eq!(core.game_boy_save_of(0)[0], 9);
    assert_eq!(core.game_boy_save_of(1)[0], 6);
    // A reset keeps both, whatever the Pak options say.
    change_option(1, c"rumble");
    core.run(1);
    *OPTION_UPDATE.lock().unwrap() = None;
    core.reset();
    *PAK_OPTION.lock().unwrap() = [None; 4];
    core.run(RUNS);
    assert_eq!(core.game_boy_save_of(0)[0], 9);
    assert_eq!(core.game_boy_save_of(1)[0], 7);
}

#[test]
fn a_voice_unit_or_mouse_option_leaves_a_subsystem_transfer_pak_in_place() {
    let rom = game_boy_rom();
    for (voice, mouse) in [(Some(c"controller 2"), None), (None, Some(c"controller 2"))] {
        let mut core = Core::load_transfer_paks(&game_boy_counter_on(1), &[&rom, &rom], 4, || {
            *VOICE_OPTION.lock().unwrap() = voice;
            *MOUSE_OPTION.lock().unwrap() = mouse;
        })
        .unwrap();
        core.run(RUNS);
        assert_eq!(core.game_boy_save_of(1)[0], 1, "{voice:?} {mouse:?}");
    }
}

#[test]
fn four_transfer_paks_each_expose_their_game_boy_save() {
    let rom = game_boy_rom();
    let mut core =
        Core::load_transfer_paks(&game_boy_counter_on(3), &[&rom[..]; 4], 6, || {}).unwrap();
    core.run(RUNS);
    for port in 0..3 {
        assert_eq!(core.game_boy_save_of(port)[0], 0, "controller {}", port + 1);
    }
    assert_eq!(core.game_boy_save_of(3)[0], 1);
}

#[test]
fn two_game_boy_cartridges_must_not_share_a_save_name() {
    // Frontends name each Game Boy save after its ROM file.
    let rom = game_boy_rom();
    let load = |paths: &[&std::ffi::CStr]| {
        Core::load_named_transfer_paks(&game_boy_counter(), &[&rom, &rom], paths, 4, || {})
            .is_some()
    };
    assert!(!load(&[c"/a/red.gb", c"/b/red.gbc"]));
    assert!(!load(&[c"/a/games.zip#red.gb", c"/b/red.gb"]));
    assert!(load(&[c"/a/red.gb", c"/a/blue.gb"]));
    assert!(load(&[c"", c""]));
}

#[test]
fn a_transfer_pak_subsystem_needs_one_game_boy_image_per_pak() {
    let rom = game_boy_rom();
    // Subsystem types 1 and 4 to 6 hold 1 and 2 to 4 Game Boy cartridges.
    for (kind, images) in [(5, 2), (4, 1), (4, 3), (1, 2), (7, 4)] {
        assert!(
            Core::load_transfer_paks(&game_boy_counter(), &vec![&rom[..]; images], kind, || {})
                .is_none(),
            "type {kind}, {images} images"
        );
    }
}

#[test]
fn the_transfer_pak_subsystem_keeps_the_game_boy_save_and_clock() {
    let mut core = Core::load_transfer_pak(&game_boy_counter(), &game_boy_rom()).unwrap();
    assert_eq!(
        *SUBSYSTEMS.lock().unwrap(),
        [
            (
                "N64 Transfer Pak".to_owned(),
                "transferpak".to_owned(),
                SUBSYSTEM_TRANSFER_PAK,
                vec![
                    (
                        "N64 Cartridge".to_owned(),
                        "n64|v64|z64".to_owned(),
                        true,
                        vec![
                            ("srm".to_owned(), MEMORY_SAVE_RAM),
                            ("rtc".to_owned(), MEMORY_RTC),
                        ],
                    ),
                    (
                        "Game Boy Cartridge".to_owned(),
                        "gb|gbc".to_owned(),
                        true,
                        vec![("sav".to_owned(), MEMORY_GAME_BOY_SAVE)],
                    ),
                ],
            ),
            (
                "N64 Cartridge and 64DD Disk".to_owned(),
                "ndd".to_owned(),
                SUBSYSTEM_DISK_DRIVE,
                vec![
                    (
                        "N64 Cartridge".to_owned(),
                        "n64|v64|z64".to_owned(),
                        true,
                        vec![
                            ("srm".to_owned(), MEMORY_SAVE_RAM),
                            ("rtc".to_owned(), MEMORY_RTC),
                        ],
                    ),
                    (
                        "64DD Disk".to_owned(),
                        "ndd|d64|m3u".to_owned(),
                        true,
                        vec![]
                    ),
                ],
            ),
            (
                "N64 Cartridge and SD Card (SummerCart64)".to_owned(),
                "sc64".to_owned(),
                SUBSYSTEM_SD_CARD,
                vec![
                    (
                        "N64 Cartridge".to_owned(),
                        "n64|v64|z64".to_owned(),
                        true,
                        vec![
                            ("srm".to_owned(), MEMORY_SAVE_RAM),
                            ("rtc".to_owned(), MEMORY_RTC),
                        ],
                    ),
                    ("SD Card Image".to_owned(), "img".to_owned(), true, vec![]),
                ],
            ),
            transfer_paks(2),
            transfer_paks(3),
            transfer_paks(4),
        ]
    );
    // The N64 cartridge keeps its usual save memory.
    assert_eq!(core.save_ram().len(), SAVE_MEMORY_BYTES);
    assert!(fresh_except(core.save_ram(), 0..0));
    let save = core.game_boy_save();
    assert_eq!(save.len(), GB_RAM_BYTES + 48);
    assert!(save[..GB_RAM_BYTES + 40].iter().all(|&byte| byte == 0));
    // The frontend loads its file: a count of 5, and a clock halted on day
    // 0x105 at 03:02:01.
    let registers = [1, 2, 3, 5, 0x41];
    save[0] = 5;
    save[GB_RAM_BYTES..GB_RAM_BYTES + 40].copy_from_slice(&clock_registers(registers));
    save[GB_RAM_BYTES + 40..].fill(0);
    // And an N64 save, which the same first run applies.
    core.set_first_word(41);
    core.run(RUNS);
    let save = core.game_boy_save();
    assert_eq!(save[0], 6);
    assert_eq!(
        save[GB_RAM_BYTES..GB_RAM_BYTES + 40],
        clock_registers(registers)
    );
    assert_ne!(
        save[GB_RAM_BYTES + 40..],
        [0; 8],
        "a run sets the write time"
    );
    assert_eq!(core.first_word(), 41, "the guest leaves the N64 save");
    // A console reset keeps the Game Boy cartridge and its RAM, whatever
    // controller 1's Pak option says.
    change_option(0, c"rumble");
    core.run(1);
    assert_eq!(core.game_boy_save()[0], 6);
    *OPTION_UPDATE.lock().unwrap() = None;
    core.reset();
    // Later tests expect the default options.
    *PAK_OPTION.lock().unwrap() = [None; 4];
    core.run(RUNS);
    assert_eq!(core.game_boy_save()[0], 7);
}

#[test]
fn reset_before_run_mounts_both_frontend_saves_and_keeps_the_transfer_pak() {
    let mut core = Core::load_transfer_pak(&game_boy_counter(), &game_boy_rom()).unwrap();
    core.set_first_word(73);
    let registers = [11, 22, 3, 14, 0x40]; // Halted clock.
    let save = core.game_boy_save();
    save[0] = 17;
    save[GB_RAM_BYTES..GB_RAM_BYTES + 40].copy_from_slice(&clock_registers(registers));
    let address = save.as_ptr();
    let original = save.to_vec();
    core.reset();
    assert_eq!(core.game_boy_save(), original);
    core.run(RUNS);
    assert_eq!(core.first_word(), 73);
    let save = core.game_boy_save();
    assert_eq!(save.as_ptr(), address);
    assert_eq!(save[0], 18);
    assert_eq!(&save[1..GB_RAM_BYTES + 40], &original[1..GB_RAM_BYTES + 40]);
}

#[test]
fn progress_protection_refuses_a_transfer_pak_state_before_first_run() {
    let n64 = game_boy_counter();
    let game_boy = game_boy_rom();
    let clock = GB_RAM_BYTES..GB_RAM_BYTES + 40;
    let older_clock = clock_registers([1, 2, 3, 5, 0x41]);
    let newer_clock = clock_registers([11, 22, 3, 14, 0x40]);

    let mut source = Core::load_transfer_pak(&n64, &game_boy).unwrap();
    source.set_first_word(73);
    let save = source.game_boy_save();
    save[0] = 5;
    save[clock.clone()].copy_from_slice(&older_clock);
    let state = serialize();
    drop(source);

    let mut protected =
        Core::load_transfer_pak_with_protection(&n64, &game_boy, Some(c"enabled")).unwrap();
    // Keep the N64 save identical to the state's so the Game Boy progress
    // is the only difference. The frontend writes both files before running.
    protected.set_first_word(73);
    protected.game_boy_save()[0] = 5;
    protected.game_boy_save()[clock.clone()].copy_from_slice(&older_clock);
    protected.reset();
    // At reset both saves matched the state. The frontend now finishes
    // loading the newer Game Boy RAM and clock.
    let n64_save = protected.save_ram().to_vec();
    let save = protected.game_boy_save();
    save[0] = 17;
    save[clock.clone()].copy_from_slice(&newer_clock);
    let game_boy_save = save.to_vec();
    capture_state_notices(true);
    assert!(!unserialize(&state));
    assert_eq!(protected.save_ram(), n64_save);
    assert_eq!(protected.game_boy_save(), game_boy_save);
    // A refused restore still lets the first run adopt the frontend's file.
    protected.game_boy_save()[0] = 18;
    protected.run(RUNS);
    assert_protection_notice("GB save");
    assert_eq!(protected.save_ram(), n64_save);
    let save = protected.game_boy_save();
    assert_eq!(save[0], 19);
    assert_eq!(save[clock.clone()], newer_clock);
    drop(protected);

    let mut rollback =
        Core::load_transfer_pak_with_protection(&n64, &game_boy, Some(c"allow rollback")).unwrap();
    rollback.save_ram().copy_from_slice(&n64_save);
    rollback.game_boy_save().copy_from_slice(&game_boy_save);
    assert!(unserialize(&state));
    rollback.run(RUNS);
    assert_eq!(rollback.save_ram(), n64_save);
    let save = rollback.game_boy_save();
    assert_eq!(save[0], 6);
    assert_eq!(save[clock], older_clock);
}

#[test]
fn protected_transfer_pak_restore_checks_all_battery_ram() {
    let n64 = game_boy_counter();
    let mut game_boy = game_boy_rom();
    game_boy[0x147] = 0x03; // MBC1 with RAM and battery.

    let mut source = Core::load_transfer_pak(&n64, &game_boy).unwrap();
    source.set_first_word(73);
    let n64_save = source.save_ram().to_vec();
    let save = source.game_boy_save();
    assert_eq!(save.len(), GB_RAM_BYTES);
    save[0] = 5;
    save[GB_RAM_BYTES - 1] = 0x77;
    let game_boy_save = save.to_vec();
    let state = serialize();
    drop(source);

    let mut target =
        Core::load_transfer_pak_with_protection(&n64, &game_boy, Some(c"enabled")).unwrap();
    target.save_ram().copy_from_slice(&n64_save);
    for offset in [0, GB_RAM_BYTES - 1] {
        let mut changed = game_boy_save.clone();
        changed[offset] ^= 1;
        target.game_boy_save().copy_from_slice(&changed);
        assert!(!unserialize(&state), "changed RAM byte {offset:#x}");
        assert_eq!(target.save_ram(), n64_save);
        assert_eq!(target.game_boy_save(), changed);
    }

    // The guest enables the mapper's RAM and advances the counter to the
    // state's value. Matching battery RAM lets it return to the earlier boot.
    target.game_boy_save().copy_from_slice(&game_boy_save);
    target.game_boy_save()[0] = 4;
    target.run(RUNS);
    assert_eq!(target.save_ram(), n64_save);
    assert_eq!(target.game_boy_save(), game_boy_save);
    assert!(unserialize(&state));
    target.run(RUNS);
    let save = target.game_boy_save();
    assert_eq!(save[0], 6);
    assert_eq!(save[1..], game_boy_save[1..]);
}

#[test]
fn protected_transfer_pak_restore_checks_the_running_clock() {
    let n64 = game_boy_counter();
    let game_boy = game_boy_rom();
    let written_at = GB_RAM_BYTES + 40;
    let clock = GB_RAM_BYTES..written_at;
    let registers = clock_registers([11, 22, 3, 14, 1]);

    let mut source = Core::load_transfer_pak(&n64, &game_boy).unwrap();
    source.set_first_word(73);
    let n64_save = source.save_ram().to_vec();
    let save = source.game_boy_save();
    save[0] = 5;
    save[clock.clone()].copy_from_slice(&registers);
    let initial_save = save.to_vec();
    let initial_state = serialize();
    source.run(RUNS);
    assert_eq!(source.save_ram(), n64_save);
    let game_boy_save = source.game_boy_save().to_vec();
    assert_eq!(game_boy_save[0], 6);
    assert_eq!(game_boy_save[clock.clone()], registers);
    let running_state = serialize();
    drop(source);

    let mut target =
        Core::load_transfer_pak_with_protection(&n64, &game_boy, Some(c"enabled")).unwrap();
    target.save_ram().copy_from_slice(&n64_save);
    let mut changed = initial_save.clone();
    changed[clock].copy_from_slice(&clock_registers([12, 22, 3, 14, 1]));
    target.game_boy_save().copy_from_slice(&changed);
    assert!(!unserialize(&initial_state), "changed RTC seconds");
    assert_eq!(target.save_ram(), n64_save);
    assert_eq!(target.game_boy_save(), changed);

    let assert_same_files = |core: &mut Core| {
        assert_eq!(core.save_ram(), n64_save);
        let save = core.game_boy_save();
        // The export's Unix write time can differ across calls.
        save[written_at..].copy_from_slice(&game_boy_save[written_at..]);
        assert_eq!(save, game_boy_save);
    };
    target.game_boy_save().copy_from_slice(&initial_save);
    target.run(RUNS);
    assert_same_files(&mut target);
    assert!(
        unserialize(&running_state),
        "same RTC at the same guest tick"
    );

    // The running RTC gains a fraction of a second during one more run.
    // Both ordinary files still match because the footer has whole seconds.
    target.run(1);
    assert_same_files(&mut target);
    assert!(!unserialize(&running_state), "different RTC subsecond");
    assert_eq!(target.game_boy_save(), game_boy_save);
}

#[test]
fn a_file_of_ram_alone_starts_the_clock_at_day_0() {
    let mut core = Core::load_transfer_pak(&game_boy_counter(), &game_boy_rom()).unwrap();
    // RetroArch copies a shorter file into the start of the memory: the
    // footer keeps the new cartridge's clock.
    let save = core.game_boy_save();
    save[..GB_RAM_BYTES].fill(9);
    core.run(RUNS);
    let save = core.game_boy_save();
    assert_eq!(save[0], 10);
    // The guest writes the rest of its 32-byte block as zeros.
    assert!(save[1..32].iter().all(|&byte| byte == 0));
    assert!(save[32..GB_RAM_BYTES].iter().all(|&byte| byte == 9));
    assert_eq!(
        save[GB_RAM_BYTES..GB_RAM_BYTES + 40],
        clock_registers([0; 5])
    );
}

#[test]
fn a_save_without_a_clock_is_all_ram() {
    // MBC1 with 8 KiB of RAM and a battery: the file is the RAM alone, and
    // its last bytes are as much the save as its first.
    let mut rom = game_boy_rom();
    rom[0x147] = 0x03;
    let mut core = Core::load_transfer_pak(&game_boy_counter(), &rom).unwrap();
    let save = core.game_boy_save();
    assert_eq!(save.len(), GB_RAM_BYTES);
    save[GB_RAM_BYTES - 1] = 0x77;
    core.run(RUNS);
    let save = core.game_boy_save();
    // The guest counts at Game Boy 0xA000 with MBC1's RAM enabled.
    assert_eq!(save[0], 1);
    assert_eq!(save[GB_RAM_BYTES - 1], 0x77);
}

#[test]
fn the_transfer_pak_subsystem_refuses_what_it_cannot_load() {
    let n64 = game_boy_counter();
    // A Game Boy image shorter than its header declares.
    assert!(Core::load_transfer_pak(&n64, &game_boy_rom()[..0x4000]).is_none());
    // A correct Game Boy slot cannot make a partial N64 swap unit valid.
    let mut partial = n64.clone();
    for unit in partial.as_chunks_mut::<4>().0 {
        unit.reverse();
    }
    partial.pop();
    assert!(Core::load_transfer_pak(&partial, &game_boy_rom()).is_none());
    // A direct-load program cannot hold a Transfer Pak.
    assert!(Core::load_transfer_pak(&[0; 64], &game_boy_rom()).is_none());
}

/// An idle guest on a cartridge whose header extension declares a Joybus
/// clock and no save.
fn clock_cartridge() -> Vec<u8> {
    let mut rom = compatibility_rom(vec![0x1000_ffff, 0], false); // b . ; nop
    rom[0x3c..0x40].copy_from_slice(b"EDE\x01");
    rom
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// The clock in a published file, and its write time.
fn published_clock(file: &[u8]) -> (pinch64_core::CartridgeClock, u64) {
    let clock = pinch64_host::cartridge_clock::mount(Some(file), None).unwrap();
    (clock, u64::from_be_bytes(file[24..32].try_into().unwrap()))
}

/// `clock`'s time `seconds` later, for some `seconds` in `range`: the guest
/// and the host may each have crossed a second boundary.
fn advanced_within(
    clock: pinch64_core::CartridgeClock,
    range: std::ops::RangeInclusive<u64>,
    time: [u8; 8],
) -> bool {
    range
        .into_iter()
        .any(|seconds| clock.advanced(seconds).time == time)
}

#[test]
fn a_cartridge_without_a_clock_exposes_no_clock_memory() {
    let mut core = Core::load(&counter()).unwrap();
    assert!(core.clock_memory().is_empty());
    core.run(1);
    assert!(core.clock_memory().is_empty());
}

#[test]
fn the_clock_file_counts_the_time_since_it_was_written() {
    let mut core = Core::load(&clock_cartridge()).unwrap();
    // Before the frontend loads a file, the memory is an unwritten file.
    let blank = pinch64_host::cartridge_clock::file(&Default::default(), u64::MAX);
    assert_eq!(core.clock_memory(), blank);
    // A file another session wrote a day, an hour and a minute ago, with
    // block 1 holding the game's bytes.
    let saved = pinch64_core::CartridgeClock {
        block1: [1, 2, 3, 4, 5, 6, 7, 8],
        time: [0x00, 0x00, 0x12, 0x15, 0x06, 0x12, 0x26, 0x01],
        ..Default::default()
    };
    let before = unix_now();
    let file = pinch64_host::cartridge_clock::file(&saved, before - 90_061);
    core.clock_memory().copy_from_slice(&file);
    core.run(RUNS);
    let after = unix_now();
    let (clock, written) = published_clock(core.clock_memory());
    assert!((before..=after).contains(&written));
    assert_eq!(clock.block1, saved.block1);
    assert_eq!(clock.control, saved.control);
    assert!(
        advanced_within(saved, 90_061..=90_061 + (after - before) + 2, clock.time),
        "{:02x?}",
        clock.time
    );
    // The guest has seen less than a second, so the next session continues
    // from that file.
    let next = core.clock_memory().to_vec();
    drop(core);
    let mut core = Core::load(&clock_cartridge()).unwrap();
    core.clock_memory().copy_from_slice(&next);
    core.run(RUNS);
    let later = unix_now();
    let (continued, _) = published_clock(core.clock_memory());
    assert!(advanced_within(
        clock,
        0..=later - written + 2,
        continued.time
    ));
}

#[test]
fn a_stopped_clock_keeps_its_time_between_sessions() {
    let mut core = Core::load(&clock_cartridge()).unwrap();
    let stopped = pinch64_core::CartridgeClock {
        control: [0x00, 0x04, 0, 0, 0, 0, 0, 0],
        time: [0x00, 0x00, 0x12, 0x15, 0x06, 0x12, 0x26, 0x01],
        ..Default::default()
    };
    let file = pinch64_host::cartridge_clock::file(&stopped, unix_now() - 90_061);
    core.clock_memory().copy_from_slice(&file);
    core.run(RUNS);
    let (clock, _) = published_clock(core.clock_memory());
    assert_eq!(clock, stopped);
}

#[test]
fn without_a_file_the_clock_starts_at_local_time() {
    let start = pinch64_host::cartridge_clock::mount(
        None,
        Some(pinch64_host::cartridge_clock::WallClock::now()),
    )
    .unwrap();
    let before = unix_now();
    let mut core = Core::load(&clock_cartridge()).unwrap();
    core.run(RUNS);
    let after = unix_now();
    let (clock, written) = published_clock(core.clock_memory());
    assert!((before..=after).contains(&written));
    assert!(advanced_within(start, 0..=after - before + 2, clock.time));
}

#[test]
fn an_early_reset_mounts_the_loaded_clock_file() {
    let mut core = Core::load(&clock_cartridge()).unwrap();
    let saved = pinch64_core::CartridgeClock {
        block1: [8, 7, 6, 5, 4, 3, 2, 1],
        time: [0x00, 0x00, 0x12, 0x15, 0x06, 0x12, 0x26, 0x01],
        ..Default::default()
    };
    let before = unix_now();
    let file = pinch64_host::cartridge_clock::file(&saved, before - 3_600);
    core.clock_memory().copy_from_slice(&file);
    // A reset before the first run cold-boots and still takes the file.
    // The first run mounts it again, so this pins the result, not the
    // reset's own mount, which nothing outside the core can observe.
    core.reset();
    core.run(RUNS);
    let after = unix_now();
    let (clock, _) = published_clock(core.clock_memory());
    assert_eq!(clock.block1, saved.block1);
    assert!(advanced_within(
        saved,
        3_600..=3_600 + (after - before) + 2,
        clock.time
    ));
}

#[test]
fn a_state_brings_back_its_clock_unless_save_protection_refuses_it() {
    let stopped = pinch64_core::CartridgeClock {
        control: [0x00, 0x04, 0, 0, 0, 0, 0, 0],
        block1: [1, 1, 1, 1, 1, 1, 1, 1],
        time: [0x00, 0x00, 0x12, 0x15, 0x06, 0x12, 0x26, 0x01],
        ..Default::default()
    };
    let mut source = Core::load(&clock_cartridge()).unwrap();
    let file = pinch64_host::cartridge_clock::file(&stopped, unix_now());
    source.clock_memory().copy_from_slice(&file);
    // At the boot tick, before any run.
    let boot_state = serialize();
    source.run(1);
    let state = serialize();
    drop(source);

    // Another file: a different stopped time. A restore uses the state's.
    let other = pinch64_core::CartridgeClock {
        time: [0x00, 0x00, 0x00, 0x01, 0x06, 0x01, 0x00, 0x01],
        ..stopped
    };
    let other_file = pinch64_host::cartridge_clock::file(&other, unix_now());
    let mut target = Core::load_with(&clock_cartridge(), allow_rollback).unwrap();
    target.clock_memory().copy_from_slice(&other_file);
    assert!(unserialize(&state));
    target.run(1);
    assert_eq!(published_clock(target.clock_memory()).0, stopped);
    drop(target);

    let mut protected = Core::load_with(&clock_cartridge(), || {
        *PROTECT_OPTION.lock().unwrap() = Some(c"enabled");
    })
    .unwrap();
    protected.clock_memory().copy_from_slice(&other_file);
    capture_state_notices(true);
    // Only the latest ordinary failure should reach the next visible run.
    assert!(!unserialize(&[0]));
    assert!(
        !unserialize(&boot_state),
        "a different clock at the same tick"
    );
    *STATE_CONTEXT.lock().unwrap() = Some(1);
    assert!(!unserialize(&[0]));
    *STATE_CONTEXT.lock().unwrap() = None;
    assert!(take_state_notices().is_empty());
    *AUDIO_VIDEO_ENABLE.lock().unwrap() = Some(AV_AUDIO);
    protected.run(1);
    assert!(take_state_notices().is_empty());
    *AUDIO_VIDEO_ENABLE.lock().unwrap() = None;
    protected.run(2);
    assert_protection_notice("clock");
    for speculative in 1..=4 {
        *STATE_CONTEXT.lock().unwrap() = Some(speculative);
        assert!(!unserialize(&boot_state));
    }
    *STATE_CONTEXT.lock().unwrap() = None;
    protected.run(1);
    assert!(take_state_notices().is_empty());
    drop(protected);
    let mut protected = Core::load_with(&clock_cartridge(), || {
        *PROTECT_OPTION.lock().unwrap() = Some(c"enabled");
    })
    .unwrap();
    protected.clock_memory().copy_from_slice(&file);
    assert!(
        !unserialize(&state),
        "the same stopped clock at another tick"
    );
    assert!(unserialize(&boot_state), "the same clock at the same tick");
    drop(protected);
    let mut protected = Core::load_with(&clock_cartridge(), || {
        *PROTECT_OPTION.lock().unwrap() = Some(c"enabled");
    })
    .unwrap();
    protected.clock_memory().copy_from_slice(&other_file);
    protected.run(1);
    assert_eq!(published_clock(protected.clock_memory()).0, other);
    // The same clock at the same tick is accepted.
    let same = serialize();
    assert!(unserialize(&same));
}

#[test]
fn the_state_size_holds_from_load_to_unload_and_nothing_else_offers_a_state() {
    // SAFETY (both helpers): each call passes a null pointer or a buffer
    // valid for its size, while the caller holds the core's turn.
    let null_buffers_refused = || unsafe {
        assert!(!retro_serialize(std::ptr::null_mut(), 64));
        assert!(!retro_unserialize(std::ptr::null(), 64));
    };
    let no_state_offered = |state: &[u8]| unsafe {
        assert_eq!(retro_serialize_size(), 0);
        let mut buffer = state.to_vec();
        assert!(!retro_serialize(buffer.as_mut_ptr().cast(), buffer.len()));
        assert!(buffer == state, "a refused save leaves the buffer alone");
        assert!(!retro_unserialize(state.as_ptr().cast(), state.len()));
        null_buffers_refused();
    };
    // The meaningful bytes of a zero-padded state.
    let used = |state: &[u8]| {
        state
            .iter()
            .rposition(|&byte| byte != 0)
            .map_or(0, |at| at + 1)
    };

    // Before any content, no state is offered.
    {
        let _turn = INSTANCE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // SAFETY: this test holds the core's turn; no content is loaded.
        unsafe { retro_init() };
        no_state_offered(&[0xa5; 64]);
        // SAFETY: as above.
        unsafe { retro_deinit() };
    }

    // Allow rollback so that restores and refusals below depend on the Pak
    // set, not on save protection.
    let core = Core::load_with(&counter(), || {
        allow_rollback();
        *PAK_OPTION.lock().unwrap() = [Some(c"none"); 4];
        *OFFER_RUMBLE.lock().unwrap() = true;
    });
    let core = PakCore(core.unwrap());
    // SAFETY: content is loaded.
    let size = unsafe { retro_serialize_size() };
    null_buffers_refused();
    let mut previous = {
        core.0.run(RUNS);
        serialize()
    };
    // Each Pak change grows or changes the state, which still fits the size
    // fixed at load, restores at once and serializes to the same bytes; a
    // state from the previous Pak set is refused without changing anything.
    let mut step = |change: &dyn Fn(), grows: bool, new_paks: bool| {
        change();
        core.0.run(RUNS);
        let state = serialize();
        assert_eq!(state.len(), size);
        if grows {
            assert!(
                used(&state) >= used(&previous) + PAK.len() / 2,
                "a 32 KiB card was added: {} -> {}",
                used(&previous),
                used(&state)
            );
        }
        assert_eq!(unserialize(&previous), !new_paks);
        if new_paks {
            assert!(serialize() == state);
        }
        assert!(unserialize(&state));
        assert!(serialize() == state);
        assert!(serialize() == state);
        let length = used(&state);
        previous = state;
        length
    };
    // Insert a Controller Pak on every port, remove one card, insert a
    // Rumble Pak there live, then reset.
    let mut four_cards = 0;
    for port in 0..4 {
        four_cards = step(&|| change_option(port, c"memory"), true, true);
    }
    let three_cards = step(&|| change_option(1, c"none"), false, true);
    assert!(
        three_cards + PAK.len() / 2 <= four_cards,
        "the card left the state"
    );
    step(&|| change_option(1, c"rumble"), false, true);
    // Reset keeps the Pak set, so the state before it still restores.
    step(&|| core.0.reset(), false, false);
    // SAFETY: content is loaded.
    assert_eq!(unsafe { retro_serialize_size() }, size);
    null_buffers_refused();

    // Between unload and deinit, even the last valid state is refused.
    // SAFETY: this test holds the core's turn.
    unsafe { retro_unload_game() };
    no_state_offered(&previous);
    // Dropping unloads again, which does nothing, then deinitializes.
    drop(core);
}

/// A guest that shows video, stores 3 through the cache at 0x8000_3000 so
/// the word lives in a dirty data-cache line over zeroed RDRAM, then copies
/// the word it reads there to the first SRAM word forever.
fn cheat_target() -> Vec<u8> {
    let mut code = Vec::new();
    configure_ntsc_vi(&mut code);
    code.extend([
        0x3c08_8000,          // lui t0, 0x8000
        0x3508_3000,          // ori t0, t0, 0x3000
        0x2409_0003,          // addiu t1, zero, 3
        0xad09_0000,          // sw t1, 0(t0)
        0x3c0c_a460,          // lui t4, PI
        0x3c0d_a000,          // lui t5, uncached RDRAM
        0x3c0a_0800,          // lui t2, SRAM (PI address 0x0800_0000)
        0x340e_0000 | BUFFER, // ori t6, zero, BUFFER
        0x340f_0003,          // ori t7, zero, four bytes minus one
        // loop:
        0x8d0b_0000,          // lw t3, 0(t0)
        0xadab_0000 | BUFFER, // sw t3, BUFFER(t5)
        0xad8e_0000,          // PI_DRAM_ADDR
        0xad8a_0004,          // PI_CART_ADDR
        0xad8f_0008,          // PI_RD_LEN copies RDRAM to SRAM
        0x8d98_0010,          // lw t8, PI_STATUS
        0x3318_0001,          // andi t8, t8, DMA_BUSY
        0x1700_fffd,          // bnez t8, back to the status read
        0,
        0x3418_0002, // ori t8, zero, 2
        0xad98_0010, // clear the PI interrupt
        0x1000_fff4, // b loop
        0,
    ]);
    compatibility_rom(code, true)
}

fn set_cheat(index: c_uint, enabled: bool, code: &std::ffi::CStr) {
    // SAFETY: `code` is a NUL-terminated string for the call.
    unsafe { retro_cheat_set(index, enabled, code.as_ptr()) };
}

#[test]
fn frontend_cheats_reach_the_value_the_game_keeps_in_its_cache() {
    // Only the accurate engine keeps a data cache.
    for engine in [c"accurate", c"fast"] {
        cheats_reach_the_value_the_game_reads(engine);
    }
}

fn cheats_reach_the_value_the_game_reads(engine: &'static std::ffi::CStr) {
    // The guest reads its own 3 without a cheat.
    let mut core = Core::load_with(&cheat_target(), || {
        *ENGINE_OPTION.lock().unwrap() = Some(engine);
    })
    .unwrap();
    core.run(RUNS);
    assert_eq!(core.first_word(), 3);
    drop(core);

    let mut core = Core::load_with(&cheat_target(), || {
        *ENGINE_OPTION.lock().unwrap() = Some(engine);
        // The state load below rolls back saved progress.
        *PROTECT_OPTION.lock().unwrap() = Some(c"allow rollback");
        *MESSAGES.lock().unwrap() = Some(MessageFrontend {
            accepts_legacy: true,
            ..MessageFrontend::default()
        });
    })
    .unwrap();
    // An entry set before the first field reaches the game once it runs.
    // (The host's cartridge tests cover the wait while the VI is off.)
    set_cheat(0, true, c"80003003 0063");
    core.run(1);
    assert_eq!(core.first_word(), 3);
    let before = serialize();
    // A cached store reaches the dirty line the game reads. A disabled
    // entry and an entry with an unsupported code apply nothing, and the
    // refusal is reported once.
    set_cheat(1, false, c"80003002 0011");
    set_cheat(2, true, c"80003001 0022+D8003000 0001");
    core.run(RUNS);
    assert_eq!(core.first_word(), 0x63);
    {
        let messages = MESSAGES.lock().unwrap();
        let notices = &messages.as_ref().unwrap().notifications;
        assert_eq!(notices.len(), 1, "one refusal notice");
        assert!(notices[0].text.contains("unsupported code"));
        assert!(!notices[0].text.contains('\n'));
    }
    // Removing the cheats does not undo the store: the game keeps it.
    // SAFETY: content is loaded.
    unsafe { retro_cheat_reset() };
    core.run(2);
    assert_eq!(core.first_word(), 0x63);
    // Codes in index order: entry 1 runs after entry 0, so its value stays.
    set_cheat(1, true, c"80003003 0011");
    set_cheat(0, true, c"80003003 0063");
    core.run(2);
    assert_eq!(core.first_word(), 0x11);
    // A conditional reads what the game would: 0x11 matches, then the
    // store changes it.
    // SAFETY: content is loaded.
    unsafe { retro_cheat_reset() };
    set_cheat(0, true, c"D0003003 0011 80003003 0044");
    core.run(2);
    assert_eq!(core.first_word(), 0x44);
    // A state binds the cheats it was saved with: `before` had entry 0
    // alone. With other entries it is refused, once, and the game goes on.
    take_notices();
    set_cheat(0, true, c"80003003 0055");
    assert!(!unserialize(&before));
    core.run(2);
    assert_eq!(core.first_word(), 0x55);
    let notices = take_notices();
    assert!(
        notices
            .iter()
            .any(|notice| notice.contains("No load (cheats)")),
        "{notices:?}"
    );
    // With the same entry again, the state, whose line still holds 3,
    // loads and the entry applies to the restored game.
    set_cheat(0, true, c"80003003 0063");
    assert!(unserialize(&before));
    core.run(RUNS);
    assert_eq!(core.first_word(), 0x63);
    // A state saved without cheats loads only once every cheat is off,
    // which is how a player returns to a clean game.
    // SAFETY: content is loaded.
    unsafe { retro_cheat_reset() };
    core.run(2);
    let clean = serialize();
    set_cheat(0, true, c"80003003 0055");
    assert!(!unserialize(&clean));
    set_cheat(0, false, c"80003003 0055");
    assert!(unserialize(&clean));
    // A console reset boots the game again, and the entries apply to it.
    set_cheat(0, true, c"80003003 0055");
    core.reset();
    core.run(RUNS);
    assert_eq!(core.first_word(), 0x55);
}

#[test]
fn frontend_button_cheats_wait_for_the_bound_gameshark_button() {
    let held = |core: &mut Core, select: bool| {
        HELD.lock().unwrap()[0] = u16::from(select) << JOYPAD_SELECT;
        core.run(2);
        HELD.lock().unwrap()[0] = 0;
        core.first_word()
    };
    // Unbound by default: holding Select stores nothing.
    let mut core = Core::load(&cheat_target()).unwrap();
    set_cheat(0, true, c"88003003 0063");
    core.run(RUNS);
    assert_eq!(held(&mut core, true), 3);
    drop(core);
    // With the option on, controller 1 Select is the button: the code
    // stores only while it is held, and the game keeps the value.
    let mut core = Core::load_with(&cheat_target(), || {
        *GAMESHARK_OPTION.lock().unwrap() = Some(c"on");
    })
    .unwrap();
    let names = INPUT_NAMES.lock().unwrap().clone();
    assert_eq!(
        names
            .get(&(0, DEVICE_JOYPAD, 0, JOYPAD_SELECT))
            .map(|n| n.to_str().unwrap()),
        Some("GameShark button")
    );
    set_cheat(0, true, c"88003003 0063");
    core.run(RUNS);
    assert_eq!(held(&mut core, false), 3);
    assert_eq!(held(&mut core, true), 0x63);
    set_cheat(0, true, c"88003003 0044");
    assert_eq!(held(&mut core, false), 0x63);
    drop(core);
    // A Voice Recognition Unit keeps Select for its word picker, so the
    // option does nothing with the unit plugged in.
    let mut core = Core::load_with(&cheat_target(), || {
        *GAMESHARK_OPTION.lock().unwrap() = Some(c"on");
        *VOICE_OPTION.lock().unwrap() = Some(c"controller 4");
    })
    .unwrap();
    let names = INPUT_NAMES.lock().unwrap().clone();
    assert_eq!(
        names
            .get(&(0, DEVICE_JOYPAD, 0, JOYPAD_SELECT))
            .map(|n| n.to_str().unwrap()),
        Some("Voice word: next")
    );
    set_cheat(0, true, c"88003003 0063");
    core.run(RUNS);
    assert_eq!(held(&mut core, true), 3);
}

#[test]
fn frontend_boot_time_cheats_apply_once_per_boot() {
    // An F0 code set before the first field stores once when codes start,
    // after the game stored its 3, and the game keeps the value.
    let mut core = Core::load(&cheat_target()).unwrap();
    set_cheat(0, true, c"F0003003 0063");
    core.run(RUNS);
    assert_eq!(core.first_word(), 0x63);
    // Turned on while the game runs, another waits for a reset.
    set_cheat(0, true, c"F0003003 0044");
    core.run(RUNS);
    assert_eq!(core.first_word(), 0x63);
    core.reset();
    core.run(RUNS);
    assert_eq!(core.first_word(), 0x44);
    // Without it, a reset leaves the game its own value.
    // SAFETY: content is loaded.
    unsafe { retro_cheat_reset() };
    core.reset();
    core.run(RUNS);
    assert_eq!(core.first_word(), 3);
}

/// RDRAM address of the voice guest's PIF frames, after its code and below
/// nothing else it uses.
const VOICE_FRAMES: u32 = 0x1000;

/// A guest that uses a Voice Recognition Unit in controller 4 as ultralib's
/// `src/voice` does, at address 0 (codeword 0): init, a dictionary of two
/// words, each one 20-byte block then a status read that loads it, then poll
/// the unit's status and, once it has heard something, ask for the result,
/// read the 36 result bytes, after which the unit listens again, and copy
/// the reply to SRAM.
fn voice_guest() -> Vec<u8> {
    let write4 = |data: [u8; 4]| pif_frame(3, &[[7, 1, 0x0c, 0, 0].as_slice(), &data].concat(), 1);
    // Leading zero halfwords, then 3, 0, the word's halfwords and 0, as
    // little-endian halfwords.
    let word = |halfwords: [u16; 3]| {
        let mut block = vec![0u16; 4];
        block.extend([3, 0]);
        block.extend(halfwords);
        block.push(0);
        let data: Vec<u8> = block.iter().flat_map(|h| h.to_le_bytes()).collect();
        pif_frame(3, &[[23, 1, 0x0a, 0, 0].as_slice(), &data].concat(), 1)
    };
    let read2 = pif_frame(3, &[3, 3, 0x0b, 0, 0], 3);
    let frames = [
        write4([0, 0, 1, 0]),
        write4([2, 0, 2, 0]),
        word([0x0123, 0x0456, 0x0789]),
        read2.clone(),
        // Shift JIS あ, い and ア: this word has a readable name.
        word([0x82a0, 0x82a2, 0x8341]),
        write4([0, 0, 6, 0]),
        pif_frame(3, &[3, 37, 0x09, 0, 0], 37),
    ];
    const READ2: u32 = 3;
    let frame = |index: u32| VOICE_FRAMES + 64 * index;
    let mut code = Vec::new();
    for index in 0..5 {
        code.extend(pif_exchange(frame(index)));
    }
    configure_ntsc_vi(&mut code);
    // The status read also loads the second word.
    let top = code.len();
    code.extend(pif_exchange(frame(READ2)));
    // The status byte follows the three skipped channels and the packet's
    // five bytes. 7 means the unit heard something.
    code.extend([
        0x3c0c_a000,                   // t4 = uncached RDRAM
        0x918d_0000 | (PIF_REPLY + 8), // t5 = status
        0x340e_0007,                   // t6 = 7
    ]);
    let back = top as i32 - code.len() as i32 - 1;
    code.extend([0x15ae_0000 | (back as u32 & 0xffff), 0]); // poll until heard
    code.extend(pif_exchange(frame(5)));
    code.extend(pif_exchange(frame(6)));
    code.extend([
        0x3c08_a460,             // lui t0, PI
        0x3409_0000 | PIF_REPLY, // t1 = the reply
        0x3c0a_0800,             // t2 = SRAM, PI address 0x0800_0000
        0x340b_003f,             // t3 = 64 bytes minus one
        0xad09_0000,             // PI_DRAM_ADDR
        0xad0a_0004,             // PI_CART_ADDR
        0xad0b_0008,             // PI_RD_LEN copies RDRAM to SRAM
    ]);
    code.extend(pi_wait());
    let back = top as i32 - code.len() as i32 - 1;
    code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    assert!(0x400 + 4 * code.len() as u32 <= PIF_REPLY);
    code.resize(((VOICE_FRAMES - 0x400) / 4) as usize, 0);
    code.extend(frames.concat());
    compatibility_rom(code, true)
}

/// The first answer of the latest result the voice guest read: a word
/// index, or 0x7fff for no match (ultralib `osVoiceGetReadData`). It follows
/// the three skipped channels, the packet's five bytes and 14 result bytes.
/// SRAM's file stores each 32-bit word's bytes reversed.
fn voice_answer(core: &mut Core) -> u16 {
    let byte = |core: &mut Core, offset: usize| core.save_ram()[SRAM][offset ^ 3];
    u16::from_le_bytes([byte(core, 22), byte(core, 23)])
}

/// The player-facing messages since the last call.
fn take_notices() -> Vec<String> {
    let mut messages = MESSAGES.lock().unwrap();
    let messages = messages.as_mut().unwrap();
    std::mem::take(&mut messages.notifications)
        .into_iter()
        .map(|notice| notice.text)
        .collect()
}

/// Press `button` on controller 1 for one run, then release it for one.
fn press(core: &Core, button: c_uint) -> Vec<String> {
    HELD.lock().unwrap()[0] = 1 << button;
    core.run(1);
    HELD.lock().unwrap()[0] = 0;
    core.run(1);
    take_notices()
}

#[test]
fn controller_1_picks_and_says_words_to_a_voice_recognition_unit() {
    // Settings go back when the core drops.
    let mut pak_core = PakCore(
        Core::load_with(&voice_guest(), || {
            *VOICE_OPTION.lock().unwrap() = Some(c"controller 4");
            // Controller 4's Pak option is set, but the unit has no Pak slot.
            PAK_OPTION.lock().unwrap()[3] = Some(c"memory");
            *MESSAGES.lock().unwrap() = Some(MessageFrontend {
                version: Some(1),
                accepts_extended: true,
                ..MessageFrontend::default()
            });
        })
        .unwrap(),
    );
    let core = &mut pak_core.0;
    let names = INPUT_NAMES.lock().unwrap().clone();
    assert_eq!(
        names
            .get(&(0, DEVICE_JOYPAD, 0, JOYPAD_SELECT))
            .map(|n| n.to_str().unwrap()),
        Some("Voice word: next")
    );
    assert_eq!(
        names
            .get(&(0, DEVICE_JOYPAD, 0, JOYPAD_L3))
            .map(|n| n.to_str().unwrap()),
        Some("Voice word: say")
    );
    // Before the guest's init the unit is not listening, so it refuses.
    assert_eq!(
        press(core, JOYPAD_L3),
        [
            "The Voice Recognition Unit is not listening. Hold the game's talk button, then press L3 again."
        ]
    );
    core.run(RUNS);
    take_notices();
    // Until the player picks a word, L3 says speech that matches none.
    // Select steps through the game's two words, then back to none.
    for (button, notice, answer) in [
        (
            JOYPAD_L3,
            "Said: speech that matches no word.",
            Some(0x7fff),
        ),
        (JOYPAD_SELECT, "Voice word 1 of 2. L3 says it.", None),
        (JOYPAD_L3, "Said: voice word 1 of 2.", Some(0)),
        (
            JOYPAD_SELECT,
            "Voice word 2 of 2, あいア. L3 says it.",
            None,
        ),
        (
            JOYPAD_SELECT,
            "Speech that matches no word. L3 says it.",
            None,
        ),
        (JOYPAD_SELECT, "Voice word 1 of 2. L3 says it.", None),
        (
            JOYPAD_SELECT,
            "Voice word 2 of 2, あいア. L3 says it.",
            None,
        ),
        (JOYPAD_L3, "Said: voice word 2 of 2, あいア.", Some(1)),
    ] {
        assert_eq!(press(core, button), [notice]);
        // The game reads each utterance, and the unit listens again.
        core.run(1);
        if let Some(answer) = answer {
            assert_eq!(voice_answer(core), answer, "{notice}");
        }
    }
    // Holding Select steps once.
    HELD.lock().unwrap()[0] = 1 << JOYPAD_SELECT;
    core.run(3);
    HELD.lock().unwrap()[0] = 0;
    core.run(1);
    assert_eq!(take_notices(), ["Speech that matches no word. L3 says it."]);
    // Live Pak changes cannot reach the unit's port.
    change_option(3, c"rumble");
    core.run(1);
    assert!(
        take_notices()
            .iter()
            .any(|notice| notice.contains("holds the Voice Recognition Unit")),
    );
    // Reset keeps the unit, which powers up not listening.
    core.reset();
    assert_eq!(
        press(core, JOYPAD_L3),
        [
            "The Voice Recognition Unit is not listening. Hold the game's talk button, then press L3 again."
        ]
    );
    drop(pak_core);

    // Without the option the buttons do nothing.
    // (A controller in port 4 would halt this guest, so use another.)
    let core = Core::load_with(&counter(), || {
        *MESSAGES.lock().unwrap() = Some(MessageFrontend {
            version: Some(1),
            accepts_extended: true,
            ..MessageFrontend::default()
        });
    })
    .unwrap();
    assert!(
        !INPUT_NAMES
            .lock()
            .unwrap()
            .contains_key(&(0, DEVICE_JOYPAD, 0, JOYPAD_L3))
    );
    core.run(RUNS);
    let notices = press(&core, JOYPAD_SELECT);
    assert!(notices.is_empty(), "{notices:?}");
    assert!(press(&core, JOYPAD_L3).is_empty());
}

/// Whether the voice test's first callback has been replaced, and the
/// commands that reached it afterwards.
static REPLACED: Mutex<bool> = Mutex::new(false);
static RETIRED_COMMANDS: Mutex<Vec<c_uint>> = Mutex::new(Vec::new());

#[test]
fn the_voice_option_query_can_replace_the_environment_before_input_descriptors() {
    // This callback replaces itself while answering the voice option, as a
    // frontend may. Later commands must reach the replacement.
    unsafe extern "C" fn first(command: c_uint, data: *mut c_void) -> bool {
        if *REPLACED.lock().unwrap() {
            RETIRED_COMMANDS.lock().unwrap().push(command);
            return false;
        }
        if command == ENVIRONMENT_GET_VARIABLE {
            // SAFETY: the core passes a writable variable with a NUL-terminated key.
            let variable = unsafe { &mut *data.cast::<Variable>() };
            // SAFETY: as above.
            let key = unsafe { std::ffi::CStr::from_ptr(variable.key) };
            if key == c"pinch64_voice_unit" {
                *REPLACED.lock().unwrap() = true;
                // SAFETY: the frontend may replace its callback reentrantly.
                unsafe { retro_set_environment(Some(environment)) };
                variable.value = c"controller 4".as_ptr();
                return true;
            }
        }
        // SAFETY: forward the core's original command and data unchanged.
        unsafe { environment(command, data) }
    }

    let core = Core::load(&counter()).unwrap();
    // SAFETY: still holding the initialized core's turn between loads.
    unsafe {
        retro_unload_game();
        retro_set_environment(Some(first));
    }
    *REPLACED.lock().unwrap() = false;
    RETIRED_COMMANDS.lock().unwrap().clear();
    INPUT_NAMES.lock().unwrap().clear();
    *VOICE_OPTION.lock().unwrap() = Some(c"controller 4");
    assert!(core.load_content(None, &voice_guest()));
    assert!(*REPLACED.lock().unwrap());
    assert_eq!(*RETIRED_COMMANDS.lock().unwrap(), Vec::<c_uint>::new());
    assert!(
        INPUT_NAMES
            .lock()
            .unwrap()
            .contains_key(&(0, DEVICE_JOYPAD, 0, JOYPAD_L3))
    );
}

/// RDRAM address of the mouse guest's PIF frame, and of the sums it keeps.
const MOUSE_FRAME: u32 = 0x1000;
const MOUSE_SUMS: u32 = 0x1080;

/// A guest that reads controller 2 with the controller read command over
/// and over, adds each reply's signed X and Y bytes to running sums, and
/// copies the sums and the latest buttons to SRAM.
fn mouse_guest() -> Vec<u8> {
    let read = pif_frame(1, &[1, 4, 1], 4);
    // The reply follows one skipped channel and the three packet bytes.
    let reply = PIF_REPLY + 4;
    let mut code = vec![
        0x0000_8021, // s0 = 0, the X sum
        0x0000_8821, // s1 = 0, the Y sum
    ];
    configure_ntsc_vi(&mut code);
    let top = code.len();
    code.extend(pif_exchange(MOUSE_FRAME));
    code.extend([
        0x3c0c_a000,               // t4 = uncached RDRAM
        0x818e_0000 | (reply + 2), // lb t6, X
        0x020e_8021,               // s0 += t6
        0x818e_0000 | (reply + 3), // lb t6, Y
        0x022e_8821,               // s1 += t6
        0x958d_0000 | reply,       // lhu t5, buttons
        0xad90_0000 | MOUSE_SUMS,
        0xad91_0000 | (MOUSE_SUMS + 4),
        0xad8d_0000 | (MOUSE_SUMS + 8),
        0x3c08_a460,              // lui t0, PI
        0x3409_0000 | MOUSE_SUMS, // t1 = the sums
        0x3c0a_0800,              // t2 = SRAM, PI address 0x0800_0000
        0x340b_000f,              // t3 = 16 bytes minus one
        0xad09_0000,              // PI_DRAM_ADDR
        0xad0a_0004,              // PI_CART_ADDR
        0xad0b_0008,              // PI_RD_LEN copies RDRAM to SRAM
    ]);
    code.extend(pi_wait());
    let back = top as i32 - code.len() as i32 - 1;
    code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    assert!(0x400 + 4 * code.len() as u32 <= PIF_REPLY);
    code.resize(((MOUSE_FRAME - 0x400) / 4) as usize, 0);
    code.extend(read);
    compatibility_rom(code, true)
}

/// The mouse guest's X and Y sums and latest buttons. SRAM's file stores
/// each 32-bit word's bytes reversed.
fn mouse_sums(core: &mut Core) -> (i32, i32, u16) {
    let sram = &core.save_ram()[SRAM];
    let word = |at: usize| i32::from_le_bytes(sram[at..at + 4].try_into().unwrap());
    (word(0), word(4), word(8) as u16)
}

#[test]
fn the_frontends_mouse_drives_an_n64_mouse() {
    let mut core = Core::load_with(&mouse_guest(), || {
        *MOUSE_OPTION.lock().unwrap() = Some(c"controller 2");
        // The mouse takes the port's controller.
        HELD.lock().unwrap()[1] = 1 << JOYPAD_START;
    })
    .unwrap();
    core.run(RUNS);
    assert_eq!(mouse_sums(&mut core), (0, 0, 0));
    // Motion reaches the guest once, with libretro's downward Y upward.
    let moves = [
        (5, 3, false, false),
        (-20, -7, true, false),
        (0, 0, false, true),
    ];
    let mut sums = (0, 0);
    for (x, y, left, right) in moves {
        MICE.lock().unwrap()[1] = [x, y, i16::from(left), i16::from(right)];
        core.run(1);
        MICE.lock().unwrap()[1] = [0, 0, i16::from(left), i16::from(right)];
        core.run(2);
        sums = (sums.0 + i32::from(x), sums.1 - i32::from(y));
        let buttons = if left { 0x8000 } else { 0 } | if right { 0x4000 } else { 0 };
        assert_eq!(mouse_sums(&mut core), (sums.0, sums.1, buttons));
    }
    // A move past a signed byte saturates.
    MICE.lock().unwrap()[1] = [300, 0, 0, 0];
    core.run(1);
    MICE.lock().unwrap()[1] = [0; 4];
    core.run(2);
    assert_eq!(mouse_sums(&mut core).0, sums.0 + 127);
    // So does one past the other end, in each axis.
    MICE.lock().unwrap()[1] = [-300, 300, 0, 0];
    core.run(1);
    MICE.lock().unwrap()[1] = [0; 4];
    core.run(2);
    assert_eq!(mouse_sums(&mut core), (sums.0 + 127 - 128, sums.1 - 128, 0));
    // Reset keeps the mouse.
    core.reset();
    core.run(RUNS);
    MICE.lock().unwrap()[1] = [9, 0, 0, 0];
    core.run(1);
    MICE.lock().unwrap()[1] = [0; 4];
    core.run(2);
    assert_eq!(mouse_sums(&mut core), (9, 0, 0));
}

#[test]
fn the_voice_unit_keeps_its_port_when_the_mouse_option_names_it() {
    // The mouse stays out, and the unit there still works.
    let core = Core::load_with(&voice_guest(), || {
        *VOICE_OPTION.lock().unwrap() = Some(c"controller 4");
        *MOUSE_OPTION.lock().unwrap() = Some(c"controller 4");
        *MESSAGES.lock().unwrap() = Some(MessageFrontend {
            version: Some(1),
            accepts_extended: true,
            ..MessageFrontend::default()
        });
    })
    .unwrap();
    core.run(RUNS);
    take_notices();
    assert_eq!(
        press(&core, JOYPAD_SELECT),
        ["Voice word 1 of 2. L3 says it."]
    );
}

// The 64DD. Disk-only content needs a drive IPL that a drive CIC
// authenticates, which no public fixture is, so these tests boot the drive
// beside a cartridge, where its IPL does not run, and check only that
// disk-only content looks for its IPL by the disk's region.

const SUBSYSTEM_DISK_DRIVE: c_uint = 2;
const ENVIRONMENT_GET_SYSTEM_DIRECTORY: c_uint = 9;
const ENVIRONMENT_GET_SAVE_DIRECTORY: c_uint = 31;
const ENVIRONMENT_SET_DISK_CONTROL_EXT_INTERFACE: c_uint = 58;
/// An NDD dump's size.
const NDD_BYTES: usize = 0x3dec800;
/// A zone 0 block: 85 sectors of 232 bytes.
const DISK_BLOCK: usize = 232 * 85;
const JAPAN: u32 = 0xe848_d316;
const USA: u32 = 0x2263_ee56;

/// `struct retro_disk_control_ext_callback` from libretro.h.
#[repr(C)]
#[derive(Clone, Copy)]
struct DiskControl {
    set_eject_state: unsafe extern "C" fn(bool) -> bool,
    get_eject_state: unsafe extern "C" fn() -> bool,
    get_image_index: unsafe extern "C" fn() -> c_uint,
    set_image_index: unsafe extern "C" fn(c_uint) -> bool,
    get_num_images: unsafe extern "C" fn() -> c_uint,
    replace_image_index: unsafe extern "C" fn(c_uint, *const GameInfo) -> bool,
    add_image_index: unsafe extern "C" fn() -> bool,
    set_initial_image: Option<unsafe extern "C" fn(c_uint, *const c_char) -> bool>,
    get_image_path: Option<unsafe extern "C" fn(c_uint, *mut c_char, usize) -> bool>,
    get_image_label: Option<unsafe extern "C" fn(c_uint, *mut c_char, usize) -> bool>,
}

/// A retail NDD dump of type 0 with no defects for `region` (the system
/// area's first word), whose LBA 24 starts with `mark`.
fn disk_image(region: u32, mark: u8) -> Vec<u8> {
    let mut record = [0u8; 0xe8];
    record[..4].copy_from_slice(&region.to_be_bytes());
    record[4] = 0x10;
    record[5] = 0x10;
    record[0x18..0x1c].fill(0xff);
    record[0x1c] = 0x80;
    let mut bytes = vec![0; NDD_BYTES];
    for lba in [0, 1, 8, 9] {
        for sector in bytes[lba * DISK_BLOCK..(lba + 1) * DISK_BLOCK]
            .as_chunks_mut::<0xe8>()
            .0
        {
            *sector = record;
        }
    }
    bytes[24 * DISK_BLOCK] = mark;
    bytes
}

/// An IPL with the drive IPL's signature that no drive CIC authenticates.
fn unsigned_ipl() -> Vec<u8> {
    let mut ipl = vec![0; 4 << 20];
    ipl[..4].copy_from_slice(&[0x80, 0x27, 0x07, 0x40]);
    ipl
}

/// A fresh system directory named `name` holding `files`.
fn system_directory(name: &str, files: &[(&str, &[u8])]) -> std::path::PathBuf {
    let directory = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    for (file, bytes) in files {
        std::fs::write(directory.join(file), bytes).unwrap();
    }
    directory
}

fn set_system_directory(directory: Option<&std::path::Path>) {
    *SYSTEM_DIRECTORY.lock().unwrap() = directory.map(c_path);
    *SAVE_DIRECTORY.lock().unwrap() = None;
    *DISK_CONTROL.lock().unwrap() = None;
}

fn c_path(path: &std::path::Path) -> std::ffi::CString {
    std::ffi::CString::new(path.to_str().unwrap()).unwrap()
}

fn disk_control() -> DiskControl {
    DISK_CONTROL
        .lock()
        .unwrap()
        .expect("the core offers disk control with a drive")
}

/// The disk control text query `query` answers for `index`.
fn disk_text(
    query: Option<unsafe extern "C" fn(c_uint, *mut c_char, usize) -> bool>,
    index: c_uint,
) -> Option<String> {
    let mut text = [0 as c_char; 256];
    // SAFETY: `text` is writable for its length.
    unsafe { query.unwrap()(index, text.as_mut_ptr(), text.len()) }.then(|| {
        // SAFETY: the core wrote a NUL-terminated string.
        unsafe { std::ffi::CStr::from_ptr(text.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    })
}

impl Core {
    /// Load the 64DD subsystem: `n64` with a drive holding `disk`, read
    /// from `disk_path`, and the IPL from `directory`.
    fn load_disk_drive(
        n64: &[u8],
        disk: &[u8],
        disk_path: Option<&std::ffi::CStr>,
        directory: Option<&std::path::Path>,
    ) -> Option<Self> {
        Self::load_disk_drive_configured(n64, disk, disk_path, directory, || {})
    }

    /// [`Self::load_disk_drive`], with `configure` run before loading, once
    /// the core is initialized.
    fn load_disk_drive_configured(
        n64: &[u8],
        disk: &[u8],
        disk_path: Option<&std::ffi::CStr>,
        directory: Option<&std::path::Path>,
        configure: impl FnOnce(),
    ) -> Option<Self> {
        Self::load_subsystem(
            SUBSYSTEM_DISK_DRIVE,
            n64,
            disk,
            disk_path,
            directory,
            configure,
        )
    }

    /// Load subsystem `kind` with `n64` and `second`, read from
    /// `second_path`, and `directory` as the system directory, after
    /// `configure` runs once the core is initialized.
    fn load_subsystem(
        kind: c_uint,
        n64: &[u8],
        second: &[u8],
        second_path: Option<&std::ffi::CStr>,
        directory: Option<&std::path::Path>,
        configure: impl FnOnce(),
    ) -> Option<Self> {
        let turn = INSTANCE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *HELD.lock().unwrap() = [0; 4];
        *LEFT_STICKS.lock().unwrap() = [[0; 2]; 4];
        *EXPANSION_OPTION.lock().unwrap() = None;
        *STICK_OPTION.lock().unwrap() = None;
        *EEPROM_OPTION.lock().unwrap() = None;
        *VOICE_OPTION.lock().unwrap() = None;
        *MOUSE_OPTION.lock().unwrap() = None;
        *BIO_OPTION.lock().unwrap() = None;
        *DEBUG_OPTION.lock().unwrap() = None;
        *GAMESHARK_OPTION.lock().unwrap() = None;
        *OPTION_UPDATE.lock().unwrap() = None;
        *PAK_OPTION.lock().unwrap() = [None; 4];
        *PROTECT_OPTION.lock().unwrap() = None;
        *AUDIO_VIDEO_ENABLE.lock().unwrap() = None;
        *ACCEPT_AV_INFO.lock().unwrap() = true;
        *MESSAGES.lock().unwrap() = None;
        set_system_directory(directory);
        // SAFETY: the callbacks keep libretro's signatures.
        unsafe {
            retro_set_environment(Some(environment));
            retro_set_video_refresh(Some(video));
            retro_set_audio_sample_batch(Some(audio));
            retro_set_input_poll(Some(poll));
            retro_set_input_state(Some(input));
            retro_init();
        }
        configure();
        let info = [(n64, None), (second, second_path)].map(|(content, path)| GameInfo {
            path: path.map_or(std::ptr::null(), std::ffi::CStr::as_ptr),
            data: content.as_ptr().cast(),
            size: content.len(),
            meta: std::ptr::null(),
        });
        // SAFETY: the core is initialized; `info` and its data outlive the call.
        let loaded = unsafe { retro_load_game_special(kind, info.as_ptr(), 2) };
        if !loaded {
            // SAFETY: as above.
            unsafe { retro_deinit() };
            return None;
        }
        Some(Self { _turn: turn })
    }

    fn save_state(&self) -> Vec<u8> {
        // SAFETY: content is loaded and the buffer is writable for its size.
        unsafe {
            let mut state = vec![0; retro_serialize_size()];
            assert!(retro_serialize(state.as_mut_ptr().cast(), state.len()));
            state
        }
    }

    fn load_state(&self, state: &[u8]) -> bool {
        // SAFETY: content is loaded and the buffer is readable for its size.
        unsafe { retro_unserialize(state.as_ptr().cast(), state.len()) }
    }
}

#[test]
fn disk_content_needs_the_ipl_for_its_region_in_the_system_directory() {
    let japanese = disk_image(JAPAN, 0);
    let american = disk_image(USA, 0);
    // No system directory, or none with the IPL the disk's region needs.
    let wrong = system_directory("dd-wrong-ipl", &[("64DD_IPL_US.bin", &unsigned_ipl())]);
    for (disk, directory) in [
        (&japanese, None),
        (&japanese, Some(wrong.as_path())),
        (
            &american,
            Some(system_directory("dd-no-ipl", &[]).as_path()),
        ),
    ] {
        assert!(
            Core::load_with(disk, || set_system_directory(directory)).is_none(),
            "{directory:?}"
        );
    }
    // The US IPL is found for the US disk (the adapter's unit tests check
    // which file each region needs); no drive CIC authenticates it, so the
    // boot still fails.
    assert!(Core::load_with(&american, || set_system_directory(Some(&wrong))).is_none());
    // A file that is not a disk image is not loaded as one.
    let mut short = japanese.clone();
    short.truncate(NDD_BYTES - 1);
    assert!(
        Core::load_configured(Some(c"short.ndd"), &short, || set_system_directory(Some(
            &wrong
        )))
        .is_none()
    );
}

#[test]
fn the_disk_drive_subsystem_swaps_disks_through_disk_control() {
    let n64 = compatibility_rom(vec![0x1000_ffff, 0], false);
    let first = disk_image(JAPAN, 1);
    let second = disk_image(JAPAN, 2);
    // Beside a cartridge, no drive CIC needs to authenticate the IPL.
    let directory = system_directory("dd-subsystem", &[("64DD_IPL.bin", &unsigned_ipl())]);
    // The subsystem needs the IPL too.
    assert!(Core::load_disk_drive(&n64, &first, None, None).is_none());
    let core = Core::load_disk_drive(
        &n64,
        &first,
        Some(c"/games/First Disk.ndd"),
        Some(&directory),
    )
    .unwrap();
    let control = disk_control();
    // SAFETY: these calls happen between runs, as a frontend makes them.
    unsafe {
        assert_eq!((control.get_num_images)(), 1);
        assert_eq!((control.get_image_index)(), 0);
        assert!(!(control.get_eject_state)());
        // The tray must be open to select another disk.
        assert!(!(control.set_image_index)(0));
    }
    assert_eq!(
        disk_text(control.get_image_label, 0).as_deref(),
        Some("First Disk")
    );
    assert_eq!(
        disk_text(control.get_image_path, 0).as_deref(),
        Some("/games/First Disk.ndd")
    );
    assert_eq!(disk_text(control.get_image_label, 1), None);
    core.run(RUNS);
    let with_first = core.save_state();

    // RetroArch's "Load New Disc": open the tray, add an index, give it a
    // disk read from its path, select it and close the tray. An added index
    // cannot be selected before it has a disk. This guest never writes the
    // disk; core tests cover what an ejected disk keeps.
    let file = directory.join("Second Disk.ndd");
    std::fs::write(&file, &second).unwrap();
    let path = std::ffi::CString::new(file.to_str().unwrap()).unwrap();
    let info = GameInfo {
        path: path.as_ptr(),
        data: std::ptr::null(),
        size: 0,
        meta: std::ptr::null(),
    };
    // SAFETY: as above; `info` and its path outlive the call.
    unsafe {
        assert!(
            !(control.replace_image_index)(0, &info),
            "the tray is closed"
        );
        assert!((control.set_eject_state)(true));
        assert!((control.get_eject_state)());
        assert!((control.set_eject_state)(true), "already open");
        assert!((control.add_image_index)());
        assert_eq!((control.get_num_images)(), 2);
        assert_eq!(disk_text(control.get_image_label, 1), None);
        assert!(!(control.set_image_index)(1));
        assert!((control.replace_image_index)(1, &info));
        assert!((control.set_image_index)(1));
        assert!((control.set_eject_state)(false));
        assert_eq!((control.get_image_index)(), 1);
    }
    assert_eq!(
        disk_text(control.get_image_label, 1).as_deref(),
        Some("Second Disk")
    );
    core.run(RUNS);
    // A state names its disk, so one saved with the first disk is refused
    // while the second is in the drive.
    let with_second = core.save_state();
    assert!(!core.load_state(&with_first));
    assert!(core.load_state(&with_second));

    // A disk that is not an image is refused and changes nothing.
    let bad = GameInfo {
        path: std::ptr::null(),
        data: [0u8; 64].as_ptr().cast(),
        size: 64,
        meta: std::ptr::null(),
    };
    // SAFETY: as above.
    unsafe {
        assert!((control.set_eject_state)(true));
        assert!(!(control.replace_image_index)(1, &bad));
        assert_eq!((control.get_num_images)(), 2);
        // Back to the first disk, as the guest left it: unwritten, so the
        // first state loads again.
        assert!((control.set_image_index)(0));
        assert!((control.set_eject_state)(false));
    }
    assert!(core.load_state(&with_first));

    // Removing the selected disk leaves the tray empty; closing it leaves
    // the drive without a disk, which a state with one cannot restore.
    // SAFETY: as above.
    unsafe {
        assert!((control.set_eject_state)(true));
        assert!((control.replace_image_index)(0, std::ptr::null()));
        assert_eq!((control.get_num_images)(), 1);
        assert_eq!((control.get_image_index)(), 1, "no disk selected");
        assert!((control.set_eject_state)(false));
    }
    core.run(RUNS);
    assert!(!core.load_state(&with_second));
    drop(core);
}

#[test]
fn a_cartridge_without_a_drive_offers_no_disk_control() {
    let directory = system_directory("dd-none", &[("64DD_IPL.bin", &unsigned_ipl())]);
    let n64 = compatibility_rom(vec![0x1000_ffff, 0], false);
    {
        let _core =
            Core::load_disk_drive(&n64, &disk_image(JAPAN, 0), None, Some(&directory)).unwrap();
        assert!(DISK_CONTROL.lock().unwrap().is_some());
    }
    let _core = Core::load_with(&n64, || {}).unwrap();
    assert!(DISK_CONTROL.lock().unwrap().is_none());
    // A frontend that sets the environment again, as RetroArch does on a
    // driver restart, still gets none.
    // SAFETY: the callback keeps libretro's signature.
    unsafe { retro_set_environment(Some(environment)) };
    assert!(DISK_CONTROL.lock().unwrap().is_none());
}

/// A save file holding a write of `fill` to LBA 30 of `disk`, in the
/// format the core documents.
fn disk_writes_file(disk: &[u8], fill: Option<u8>) -> Vec<u8> {
    let image = pinch64_core::DiskImage::from_dump(disk).unwrap();
    let mut file = b"P64DDW\x00\x01".to_vec();
    file.extend(image.sha256());
    file.extend(u32::from(fill.is_some()).to_be_bytes());
    if let Some(fill) = fill {
        file.extend(30u16.to_be_bytes());
        file.extend(vec![fill; DISK_BLOCK]);
    }
    file
}

/// Put `bytes` in the save `file`, on Unix as a link into another folder, as
/// some players sync their saves. Returns somebody else's file beside it.
fn place_save(file: &std::path::Path, bytes: &[u8]) -> std::path::PathBuf {
    #[cfg(unix)]
    {
        let synced = file.with_file_name("synced");
        std::fs::create_dir_all(&synced).unwrap();
        let target = synced.join(file.file_name().unwrap());
        std::fs::write(&target, bytes).unwrap();
        let _ = std::fs::remove_file(file);
        std::os::unix::fs::symlink(&target, file).unwrap();
    }
    #[cfg(not(unix))]
    std::fs::write(file, bytes).unwrap();
    let other = file.with_added_extension("tmp");
    std::fs::write(&other, b"not a save").unwrap();
    other
}

#[test]
fn disk_writes_are_kept_in_the_save_directory_between_sessions() {
    let n64 = compatibility_rom(vec![0x1000_ffff, 0], false);
    let disk = disk_image(JAPAN, 1);
    let directory = system_directory("dd-saves", &[("64DD_IPL.bin", &unsigned_ipl())]);
    let saves = system_directory("dd-saves-files", &[]);
    let file = saves.join("Saved Disk.pinch64-disk");
    let load = |protect: Option<&'static std::ffi::CStr>| {
        Core::load_disk_drive_configured(
            &n64,
            &disk,
            Some(c"/games/Saved Disk.ndd"),
            Some(&directory),
            || {
                *SAVE_DIRECTORY.lock().unwrap() = Some(c_path(&saves));
                *PROTECT_OPTION.lock().unwrap() = protect;
            },
        )
        .unwrap()
    };

    // Unwritten, the disk leaves no file.
    let core = load(None);
    core.run(RUNS);
    let unwritten = core.save_state();
    assert!(core.load_state(&unwritten));
    drop(core);
    assert!(!file.exists());

    // A file the core saved before puts its writes back at load. Save
    // protection then refuses a state without them, and a session that
    // changes nothing leaves the file as it is.
    let written = disk_writes_file(&disk, Some(0x5a));
    let other = place_save(&file, &written);
    let core = load(None);
    core.run(RUNS);
    assert!(!core.load_state(&unwritten));
    let with_writes = core.save_state();
    drop(core);
    assert_eq!(std::fs::read(&file).unwrap(), written);

    // Rolling back is saved when the disk is ejected, and again at unload.
    let core = load(Some(c"allow rollback"));
    assert!(core.load_state(&unwritten));
    let control = disk_control();
    // SAFETY: these calls happen between runs, as a frontend makes them.
    unsafe { assert!((control.set_eject_state)(true)) };
    let empty = disk_writes_file(&disk, None);
    assert_eq!(std::fs::read(&file).unwrap(), empty);
    assert!(!saves.join("Saved Disk.pinch64-disk.p64").exists());
    assert_eq!(std::fs::read(&other).unwrap(), b"not a save");
    #[cfg(unix)]
    assert!(std::fs::symlink_metadata(&file).unwrap().is_symlink());
    // SAFETY: as above.
    unsafe { assert!((control.set_eject_state)(false)) };
    assert!(core.load_state(&with_writes));
    drop(core);
    assert_eq!(std::fs::read(&file).unwrap(), written);

    // A file for another disk is left as it is, and nothing is saved.
    let other = disk_writes_file(&disk_image(JAPAN, 2), Some(1));
    std::fs::write(&file, &other).unwrap();
    let core = load(Some(c"allow rollback"));
    assert!(core.load_state(&with_writes));
    core.run(RUNS);
    drop(core);
    assert_eq!(std::fs::read(&file).unwrap(), other);
    std::fs::remove_dir_all(&saves).unwrap();
}

#[test]
fn a_playlist_lists_its_disks_and_starts_with_the_frontends_choice() {
    let n64 = compatibility_rom(vec![0x1000_ffff, 0], false);
    let directory = system_directory(
        "dd-playlist",
        &[
            ("64DD_IPL.bin", &unsigned_ipl()),
            ("First.ndd", &disk_image(JAPAN, 1)),
            ("Second.d64", b"not a disk"),
        ],
    );
    std::fs::create_dir(directory.join("sub")).unwrap();
    std::fs::write(directory.join("sub/Second.ndd"), disk_image(JAPAN, 2)).unwrap();
    let playlist = directory.join("Set.m3u");
    let text = b"# two disks\nFirst.ndd\nsub/Second.ndd | Disk B\n";
    std::fs::write(&playlist, text).unwrap();
    let second = c_path(&directory.join("sub/Second.ndd"));
    let load = |initial: Option<(c_uint, &std::ffi::CStr)>| {
        Core::load_disk_drive_configured(
            &n64,
            text,
            Some(&c_path(&playlist)),
            Some(&directory),
            || {
                // Offered before content, so the frontend can choose.
                let control = disk_control();
                if let Some((index, path)) = initial {
                    // SAFETY: a frontend calls this before loading content.
                    assert!(unsafe { control.set_initial_image.unwrap()(index, path.as_ptr()) });
                }
            },
        )
    };

    let core = load(Some((1, &second))).unwrap();
    let control = disk_control();
    // SAFETY: these calls happen between runs, as a frontend makes them.
    unsafe {
        assert_eq!((control.get_num_images)(), 2);
        assert_eq!((control.get_image_index)(), 1);
    }
    assert_eq!(
        disk_text(control.get_image_label, 0).as_deref(),
        Some("First")
    );
    assert_eq!(
        disk_text(control.get_image_label, 1).as_deref(),
        Some("Disk B")
    );
    assert_eq!(
        disk_text(control.get_image_path, 1).as_deref(),
        second.to_str().ok()
    );
    core.run(RUNS);
    drop(core);

    // A choice whose path does not match its index starts with the first.
    let core = load(Some((0, &second))).unwrap();
    // SAFETY: as above.
    assert_eq!(unsafe { (disk_control().get_image_index)() }, 0);
    drop(core);
    let core = load(None).unwrap();
    // SAFETY: as above.
    assert_eq!(unsafe { (disk_control().get_image_index)() }, 0);
    drop(core);

    // A playlist naming a file that is not a disk image is refused.
    let bad = b"First.ndd\nSecond.d64\n";
    std::fs::write(&playlist, bad).unwrap();
    assert!(Core::load_disk_drive(&n64, bad, Some(&c_path(&playlist)), Some(&directory)).is_none());
}

/// RDRAM address of the Bio Sensor guest's PIF frames.
const BIO_FRAMES: u32 = 0x1000;

/// A guest that asks for controller 1's status, then reads Pak block
/// 0xc000 (address checksum 0x1b) over and over and copies the first
/// data byte to SRAM: 0x00 during a beat and 0x03 between beats on a Bio
/// Sensor (Raphnet's measurements).
fn bio_guest() -> Vec<u8> {
    let status = pif_frame(0, &[1, 3, 0], 3);
    let read = pif_frame(0, &[3, 33, 2, 0xc0, 0x1b], 33);
    let mut code = Vec::new();
    configure_ntsc_vi(&mut code);
    // Ask for the status each time, as games do: the Pak reports its
    // insertion again whenever its controller connects.
    let top = code.len();
    code.extend(pif_exchange(BIO_FRAMES));
    code.extend(pif_exchange(BIO_FRAMES + 64));
    code.extend([
        0x3c0c_a000,                   // t4 = uncached RDRAM
        0x918d_0000 | (PIF_REPLY + 5), // t5 = the first data byte
        0xad8d_0000 | (PIF_REPLY + 0x80),
        0x3c08_a460,                      // lui t0, PI
        0x3409_0000 | (PIF_REPLY + 0x80), // t1 = the copy
        0x3c0a_0800,                      // t2 = SRAM, PI address 0x0800_0000
        0x340b_0003,                      // t3 = 4 bytes minus one
        0xad09_0000,                      // PI_DRAM_ADDR
        0xad0a_0004,                      // PI_CART_ADDR
        0xad0b_0008,                      // PI_RD_LEN copies RDRAM to SRAM
    ]);
    code.extend(pi_wait());
    let back = top as i32 - code.len() as i32 - 1;
    code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    assert!(0x400 + 4 * code.len() as u32 <= PIF_REPLY);
    code.resize(((BIO_FRAMES - 0x400) / 4) as usize, 0);
    code.extend(status);
    code.extend(read);
    compatibility_rom(code, true)
}

/// The Bio Sensor guest's byte, which it stores as the low byte of a
/// 32-bit word; SRAM's file stores each word's bytes reversed.
fn bio_byte(core: &mut Core) -> u8 {
    core.save_ram()[SRAM][0]
}

/// Run `fields` single fields and return each beat's first field, counted
/// from the start, and its length in fields. A beat already under way at
/// the start is left out.
fn beat_runs(core: &mut Core, fields: usize) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut last = bio_byte(core);
    for field in 0..fields {
        core.run(1);
        let now = bio_byte(core);
        assert!(now == 0x00 || now == 0x03, "{now:#x}");
        match (last, now) {
            (0x03, 0x00) => runs.push((field, 1)),
            (0x00, 0x00) => {
                if let Some(run) = runs.last_mut().filter(|run| run.0 + run.1 == field) {
                    run.1 += 1;
                }
            }
            _ => {}
        }
        last = now;
    }
    runs
}

#[test]
fn the_bio_sensor_option_beats_in_controller_1() {
    // PakCore resets the Pak options while it still holds the turn.
    let mut core = PakCore(
        Core::load_with(&bio_guest(), || {
            *BIO_OPTION.lock().unwrap() = Some(c"60 bpm");
            // Controller 1's Pak option is set, but the sensor takes the slot.
            PAK_OPTION.lock().unwrap()[0] = Some(c"rumble");
        })
        .unwrap(),
    );
    core.0.run(RUNS);
    // 60 beats a minute, each 200 ms: at about 60 fields a second, a beat
    // starts every 60 fields and reads for 12.
    let runs = beat_runs(&mut core.0, 300);
    assert!((4..=6).contains(&runs.len()), "{runs:?}");
    for pair in runs.windows(2) {
        assert!(pair[1].0.abs_diff(pair[0].0).abs_diff(60) <= 1, "{runs:?}");
    }
    // The last run may be cut off by the end of the window.
    for &(_, length) in &runs[..runs.len() - 1] {
        assert!(length.abs_diff(12) <= 1, "{runs:?}");
    }
    // Reset keeps the sensor.
    core.0.reset();
    core.0.run(RUNS);
    let mut seen = [false; 2];
    for _ in 0..90 {
        core.0.run(1);
        seen[usize::from(bio_byte(&mut core.0) == 0x03)] = true;
    }
    assert_eq!(seen, [true; 2]);
    drop(core);

    // Without the option, the slot answers as it holds: here a Rumble Pak,
    // whose 0xc000 block reads zero, and never 0x03.
    let mut core = PakCore(
        Core::load_with(&bio_guest(), || {
            PAK_OPTION.lock().unwrap()[0] = Some(c"rumble");
        })
        .unwrap(),
    );
    core.0.run(RUNS);
    for _ in 0..90 {
        core.0.run(1);
        assert_eq!(bio_byte(&mut core.0), 0x00);
    }
}

#[test]
fn a_state_with_the_bio_sensor_loads_only_at_the_same_rate() {
    let state = {
        let core = Core::load_with(&bio_guest(), || {
            *BIO_OPTION.lock().unwrap() = Some(c"60 bpm");
        })
        .unwrap();
        core.run(RUNS);
        serialize()
    };
    for (rate, accepted) in [
        (Some(c"70 bpm"), false),
        (None, false),
        (Some(c"60 bpm"), true),
    ] {
        // Allow the older save in the state, so only the sensor decides.
        let mut core = Core::load_with(&bio_guest(), || {
            allow_rollback();
            *BIO_OPTION.lock().unwrap() = rate;
        })
        .unwrap();
        core.run(1);
        assert_eq!(unserialize(&state), accepted, "{rate:?}");
        if accepted {
            // The restored sensor still beats.
            assert!(!beat_runs(&mut core, 120).is_empty());
        }
    }
}

#[test]
fn the_mouse_option_cannot_take_the_bio_sensors_controller() {
    // The mouse would unplug controller 1's Pak slot; the sensor stays and
    // still beats there.
    let mut core = Core::load_with(&bio_guest(), || {
        *BIO_OPTION.lock().unwrap() = Some(c"60 bpm");
        *MOUSE_OPTION.lock().unwrap() = Some(c"controller 1");
    })
    .unwrap();
    core.run(RUNS);
    assert!(!beat_runs(&mut core, 120).is_empty());
}

#[test]
fn the_transfer_pak_subsystem_keeps_controller_1_from_the_bio_sensor() {
    // The Transfer Pak stays in controller 1, so its block never reads
    // the sensor's resting 0x03.
    let mut core = Core::load_transfer_pak_with(&bio_guest(), &game_boy_rom(), || {
        *BIO_OPTION.lock().unwrap() = Some(c"60 bpm");
    })
    .unwrap();
    core.run(RUNS);
    for _ in 0..90 {
        core.run(1);
        assert_ne!(bio_byte(&mut core), 0x03);
    }
}

/// libdragon's UNFLoader USB log, which runs only with a SummerCart64.
const USB_LOG: &[u8] =
    include_bytes!("../../pinch64-headless/tests/fixtures/libdragon-sc64-usb/usblog.z64");

#[test]
fn a_state_with_the_debug_boards_loads_only_with_them() {
    let state = {
        let core = Core::load_with(USB_LOG, || {
            *DEBUG_OPTION.lock().unwrap() = Some(c"on");
        })
        .unwrap();
        core.run(RUNS);
        serialize()
    };
    let without = {
        let core = Core::load_with(USB_LOG, || {}).unwrap();
        core.run(RUNS);
        serialize()
    };
    for (option, accepted) in [(None, false), (Some(c"off"), false), (Some(c"on"), true)] {
        let core = Core::load_with(USB_LOG, || {
            allow_rollback();
            *DEBUG_OPTION.lock().unwrap() = option;
        })
        .unwrap();
        core.run(1);
        assert_eq!(unserialize(&state), accepted, "{option:?}");
        // A state without the boards loads only without them.
        assert_eq!(unserialize(&without), !accepted, "{option:?}");
        if accepted {
            // Reset keeps the boards.
            core.reset();
            core.run(RUNS);
            assert!(unserialize(&state));
            core.run(RUNS);
        }
    }
}

// The SummerCart64 subsystem's SD card.

const SUBSYSTEM_SD_CARD: c_uint = 3;

/// A cartridge that unlocks its SummerCart64, initializes the SD card and
/// writes `marker` to the start of sector 1, as libcart's `sc_*` driver
/// does, then waits.
fn sd_card_writer(marker: &[u8; 4]) -> Vec<u8> {
    // Each store is followed by a load, so the next finds the PI idle.
    let put = |code: &mut Vec<u32>, offset: u32, value: u32| {
        code.extend(store(offset, value));
        code.push(0x8d00_0000 | offset); // lw zero, offset(t0)
    };
    let mut code = vec![0x3c08_bfff]; // lui t0, the register file
    for key in [0, 0x5f55_4e4c, 0x4f43_4b5f] {
        put(&mut code, 0x10, key);
    }
    let command = |code: &mut Vec<u32>, command: u8, data0: u32, data1: u32| {
        put(code, 4, data0);
        put(code, 8, data1);
        put(code, 0, u32::from(command));
    };
    command(&mut code, b'i', 0, 1); // SD init
    code.push(0x3c08_bffe); // lui t0, the data buffer
    put(&mut code, 0, u32::from_be_bytes(*marker));
    code.push(0x3c08_bfff);
    command(&mut code, b'I', 1, 0); // sector 1
    command(&mut code, b'S', 0x1ffe_0000, 1); // write one sector
    code.extend([0x1000_ffff, 0]);
    compatibility_rom(code, false)
}

/// Four sectors of 0x11.
fn sd_card_image() -> Vec<u8> {
    vec![0x11; 4 * 512]
}

/// The writes file the core keeps for `card` with sector 1 starting
/// with `marker` and zero after it, or with nothing written.
fn sd_card_writes_file(card: &[u8], marker: Option<&[u8; 4]>) -> Vec<u8> {
    let image = pinch64_core::SdCardImage::new(card.into()).unwrap();
    let mut file = b"P64SDW\x00\x01".to_vec();
    file.extend(image.sha256());
    file.extend(u32::from(marker.is_some()).to_be_bytes());
    if let Some(marker) = marker {
        file.extend(1u32.to_be_bytes());
        let mut sector = vec![0; 512];
        sector[..4].copy_from_slice(marker);
        file.extend(sector);
    }
    file
}

#[test]
fn sd_card_writes_are_kept_in_the_save_directory_between_sessions() {
    let card = sd_card_image();
    let saves = system_directory("sd-saves-files", &[]);
    let file = saves.join("Homebrew Card.pinch64-sd");
    let load = |n64: &[u8], card: &[u8], protect: Option<&'static std::ffi::CStr>| {
        Core::load_subsystem(
            SUBSYSTEM_SD_CARD,
            n64,
            card,
            Some(c"/cards/Homebrew Card.img"),
            None,
            || {
                *SAVE_DIRECTORY.lock().unwrap() = Some(c_path(&saves));
                *PROTECT_OPTION.lock().unwrap() = protect;
            },
        )
    };
    let first = sd_card_writer(b"ONE!");
    let second = sd_card_writer(b"TWO!");

    // The guest's write reaches the file when the content closes.
    let core = load(&first, &card, None).unwrap();
    let unwritten = core.save_state();
    core.run(RUNS);
    let one = core.save_state();
    // Save protection refuses a state from before the write.
    assert!(!core.load_state(&unwritten));
    drop(core);
    let written = sd_card_writes_file(&card, Some(b"ONE!"));
    assert_eq!(std::fs::read(&file).unwrap(), written);
    assert!(!saves.join("Homebrew Card.pinch64-sd.p64").exists());
    let other = place_save(&file, &written);

    // The next session starts with the card as the guest left it, under the
    // same identity: the first session's state loads, a state without the
    // write does not, and a guest that writes the same bytes changes
    // nothing.
    let core = load(&first, &card, None).unwrap();
    assert!(core.load_state(&one));
    assert!(!core.load_state(&unwritten));
    core.run(RUNS);
    drop(core);
    assert_eq!(std::fs::read(&file).unwrap(), written);

    // New writes replace the file; with rollback allowed, a state from
    // before them takes the card back, and that is saved too.
    let core = load(&second, &card, Some(c"allow rollback")).unwrap();
    let before_two = core.save_state();
    core.run(RUNS);
    drop(core);
    assert_eq!(
        std::fs::read(&file).unwrap(),
        sd_card_writes_file(&card, Some(b"TWO!"))
    );
    assert_eq!(std::fs::read(&other).unwrap(), b"not a save");
    #[cfg(unix)]
    assert!(std::fs::symlink_metadata(&file).unwrap().is_symlink());
    let core = load(&second, &card, Some(c"allow rollback")).unwrap();
    assert!(core.load_state(&before_two));
    drop(core);
    assert_eq!(std::fs::read(&file).unwrap(), written);

    // The state from before the first write, refused under protection
    // above, loads with rollback allowed, and the empty card is saved: the
    // SD card check is what refused it.
    let core = load(&first, &card, Some(c"allow rollback")).unwrap();
    assert!(core.load_state(&unwritten));
    drop(core);
    assert_eq!(
        std::fs::read(&file).unwrap(),
        sd_card_writes_file(&card, None)
    );

    // A file for another card is left as it is, and nothing is saved.
    let other = sd_card_writes_file(&vec![0x22; 512], Some(b"ONE!"));
    std::fs::write(&file, &other).unwrap();
    let core = load(&first, &card, None).unwrap();
    core.run(RUNS);
    drop(core);
    assert_eq!(std::fs::read(&file).unwrap(), other);

    // The subsystem needs a cartridge and a card of whole sectors.
    assert!(load(&card, &card, None).is_none());
    assert!(load(&first, &card[..511], None).is_none());
    assert!(load(&first, &[], None).is_none());
    std::fs::remove_dir_all(&saves).unwrap();
}
