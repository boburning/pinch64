// SPDX-License-Identifier: GPL-3.0-or-later

//! Generate four authored player diagnostics in a new directory.
//! Use a disposable profile. The interactive cases write SRAM and can
//! change a Controller Pak. See docs/TESTING.md for the expected results.
//!
//! A libdragon IPL3 image whose base RDP fill follows the Joybus A button.
//! Expanded memory initially draws blue from a framebuffer above 4 MiB.
//! Each new B press advances the same persistent SRAM counter as boot.
//! Boot also advances the counter on the Controller Pak in port 1.
//! Each new Z press advances that counter without changing SRAM.
//! A third image spins after boot without configuring the VI, so it never
//! starts a field. A fourth scans out untouched, black RDRAM and spins.

#[path = "../tests/support/mod.rs"]
mod support;

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::PathBuf;

use support::{
    count_pak, count_sram, fill_list, pak_counter_frames, pif_exchange, rom, store, vi_ntsc,
};

const FRAMEBUFFER: u32 = 0x0010_0000;
const EXPANDED_FRAMEBUFFER: u32 = 0x0050_0000;
const POLL: u32 = 0xa00;
const REPLY: u32 = 0xa40;
const LIST: u32 = 0xd00;
const PAK_FRAMES: u32 = 0xe00;
const PAK_REPLY: u32 = 0xf00;
// An AI transfer ending on an 8 KiB boundary advances the next DMA by
// another 8 KiB. Keep the repeated stereo signal inside its buffer.
const PCM: u32 = 0x2010;
const PCM_FRAMES: u32 = 32_768;

fn kick(code: &mut Vec<u32>) {
    code.push(0x3c08_a410); // lui t0, DPC
    code.extend(store(0x00, LIST));
    code.extend(store(0x04, LIST + 4 * 12));
}

fn branch(code: &mut [u32], index: usize, target: usize) {
    let offset = i16::try_from(target as isize - (index + 1) as isize).unwrap();
    code[index] |= u16::from_le_bytes(offset.to_le_bytes()) as u32;
}

fn interactive() -> Vec<u8> {
    assert_eq!(PCM % 8, 0);
    assert_eq!((4 * PCM_FRAMES) % 8, 0);
    assert_ne!((PCM + 4 * PCM_FRAMES) % 0x2000, 0);
    // Exercise both compilers before the first save write. The ordinary
    // loop compiler handles the first countdown. The second has a forward
    // skip, giving the block cache a productive entry to reuse on Restart.
    // Its slot decrements on both paths. The two uses of the second loop
    // overwrite t0 and t1 before reading them again.
    let mut code = vec![
        0x2408_0200, // addiu t0, zero, 512
        0x2508_ffff, // loop: addiu t0, t0, -1
        0x1500_fffe, // bnez t0, loop
        0,
    ];
    let branch_loop = [
        0x2408_2000, // addiu t0, zero, 8192
        0x3109_000f, // row: andi t1, t0, 15
        0x1120_0002, // beqz t1, next
        0x2508_ffff, // addiu t0, t0, -1
        0x2529_0001, // addiu t1, t1, 1
        0x1500_fffb, // next: bnez t0, row
        0,
    ];
    code.extend(branch_loop);
    code.extend(count_sram(0xc00));
    let increment_pak = count_pak(0, PAK_FRAMES, PAK_REPLY);
    code.extend_from_slice(&increment_pak);
    // The pinned libdragon compatibility loader leaves installed memory
    // size at 0x80000318 (boot/loader_compat.c). Read through KSEG1.
    code.extend([0x3c0c_a000, 0x8d8d_0318, 0x3c0e_0080]); // t5 = size, t6 = 8 MiB
    let standard = code.len();
    code.extend([0x15ae_0000, 0]); // bne t5, t6, standard
    code.extend(vi_ntsc(EXPANDED_FRAMEBUFFER));
    code.push(0x3c08_a000); // lui t0, uncached RDRAM
    code.extend(store(LIST + 4, EXPANDED_FRAMEBUFFER)); // SET_COLOR_IMAGE address
    code.extend(store(LIST + 28, 0x003f_003f)); // two blue RGBA5551 pixels
    let start = code.len();
    code.extend([0x1000_0000, 0]); // b kick_target
    let standard_target = code.len();
    code.extend(vi_ntsc(FRAMEBUFFER));
    let kick_target = code.len();
    branch(&mut code, standard, standard_target);
    branch(&mut code, start, kick_target);
    kick(&mut code);
    code.push(0x3c08_a450); // lui t0, AI
    for (offset, value) in [
        (0x10, 1522), // NTSC DAC rate, approximately 32 kHz
        (0x14, 15),
        (0x08, 1),
        (0x00, PCM),
        (0x04, 4 * PCM_FRAMES),
    ] {
        code.extend(store(offset, value));
    }
    code.push(0x0000_8025); // or s0, zero, zero. The initial fill was already submitted.
    code.push(0x0000_8825); // or s1, zero, zero. No previous B press.
    code.push(0x0000_9025); // or s2, zero, zero. No previous Z press.
    // Run a second copy each field so a temporary state captured after
    // boot can revisit compiled code before the next button response.
    let read = code.len();
    code.extend(branch_loop);
    // Poll at VI line 32 each field, leaving SI idle at the presentation
    // boundary where the paused workflow needs to change Controller Paks.
    // Even the poll alone takes longer than one scanline.
    code.extend([
        0x3c08_a440, // lui t0, VI
        0x8d09_0010, // lw t1, VI_CURRENT(t0)
        0x3929_0040, // xori t1, t1, 64 (half-lines)
        0x1520_fffd, // bnez t1, wait for line 32
        0,
    ]);
    code.extend(pif_exchange(POLL, REPLY));
    code.push(0x3c0c_a000); // lui t4, uncached RDRAM
    code.push(0x918d_0000 | (REPLY + 3)); // lbu t5, PIF controller reply
    code.push(0x31ae_0040); // andi t6, t5, B button bit
    let same_b = code.len();
    code.extend([0x11d1_0000, 0]); // beq t6, s1, test_z
    code.push(0x01c0_8825); // or s1, t6, zero
    let released_b = code.len();
    code.extend([0x11c0_0000, 0]); // beqz t6, test_z
    code.extend(count_sram(0xc10));
    let test_z = code.len();
    branch(&mut code, same_b, test_z);
    branch(&mut code, released_b, test_z);
    code.push(0x3c0c_a000); // restore t4 after the PI wait loop
    code.push(0x918d_0000 | (REPLY + 3)); // reload after SRAM DMA
    code.push(0x31ae_0020); // andi t6, t5, Z button bit
    let same_z = code.len();
    code.extend([0x11d2_0000, 0]); // beq t6, s2, test_a
    code.push(0x01c0_9025); // or s2, t6, zero
    let released_z = code.len();
    code.extend([0x11c0_0000, 0]); // beqz t6, test_a
    code.extend(increment_pak);
    let test_a = code.len();
    branch(&mut code, same_z, test_a);
    branch(&mut code, released_z, test_a);
    code.push(0x3c0c_a000); // restore t4 after the SI wait loop
    code.push(0x918d_0000 | (REPLY + 3)); // the controller reply has its own buffer
    code.push(0x31ad_0080); // andi t5, t5, A button bit
    let same = code.len();
    code.extend([0x11b0_0000, 0]); // beq t5, s0, audio
    code.push(0x01a0_8025); // or s0, t5, zero
    let held = code.len();
    code.extend([0x15a0_0000, 0]); // bnez t5, green
    code.push(0x3c09_f801); // lui t1, red
    let red = code.len();
    code.extend([0x1000_0000, 0x3529_f801]); // b redraw, fill lower pixel in delay slot
    let green = code.len();
    code.extend([0x3c09_07c1, 0x3529_07c1]); // lui / ori t1, green
    let redraw = code.len();
    code.push(0xad89_0000 | (LIST + 28)); // sw t1, RDP SET_FILL_COLOR data
    kick(&mut code);
    let audio = code.len();
    code.extend([
        0x3c08_a450, // lui t0, AI
        0x8d0a_000c, // lw t2, AI_STATUS
    ]);
    let fifo_full = code.len();
    code.extend([0x0540_0000, 0]); // bltz t2, next, when bit 31 (FIFO full) is set
    code.extend(store(0x00, PCM));
    code.extend(store(0x04, 4 * PCM_FRAMES));
    let next = code.len();
    code.extend([0x1000_0000, 0]); // b read
    for (from, to) in [
        (same, audio),
        (held, green),
        (red, redraw),
        (fifo_full, next),
        (next, read),
    ] {
        branch(&mut code, from, to);
    }
    assert!(0x400 + 4 * code.len() as u32 <= POLL);
    code.resize(((POLL - 0x400) / 4) as usize, 0);
    // Channel 0: send 1 byte, receive 4 bytes, command 1, 4-byte reply,
    // end marker FE; byte 63 is the PIF configure bit.
    code.extend([0x0104_01ff, 0xffff_fffe]);
    code.resize(((POLL + 60 - 0x400) / 4) as usize, 0);
    code.push(1);
    code.resize(((LIST - 0x400) / 4) as usize, 0);
    code.extend(fill_list(FRAMEBUFFER));
    code.resize(((PAK_FRAMES - 0x400) / 4) as usize, 0);
    code.extend(pak_counter_frames(0));
    code.resize(((PCM - 0x400) / 4) as usize, 0);
    code.extend(std::iter::repeat_n(0x1000_2000, PCM_FRAMES as usize));
    rom(code)
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let directory = match (args.next(), args.next()) {
        (Some(path), None) if !path.as_encoded_bytes().starts_with(b"-") => PathBuf::from(path),
        _ => return Err(io::Error::other("usage: player-probe NEW_DIRECTORY")),
    };
    fs::create_dir(&directory)?;
    let write = |name: &str, bytes: &[u8]| File::create_new(directory.join(name))?.write_all(bytes);

    let mut image = interactive();
    write("fill-input.z64", &image)?;
    // Keep the same guest code. Setting bit 0 in this ED header also
    // enables the Joybus clock. The two images have separate save paths.
    image[0x3f] ^= 1;
    write("alternate.z64", &image)?;
    let blank = rom(vec![
        0x1000_ffff, // b .
        0,
    ]);
    write("blank-vi.z64", &blank)?;
    let mut dark = vi_ntsc(FRAMEBUFFER);
    dark.extend([
        0x1000_ffff, // b .
        0,
    ]);
    write("dark-vi.z64", &rom(dark))
}
