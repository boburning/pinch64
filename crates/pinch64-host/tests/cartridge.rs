// SPDX-License-Identifier: GPL-3.0-or-later

//! Cartridge sessions boot authored guests through the core's production path,
//! libdragon's compatibility IPL3 (`pinch64-core/tests/fixtures`), and run them
//! one VI field at a time. The guests are hand-assembled MIPS; their Joybus
//! frames follow N64brew "Joybus Protocol" rev. 5942 and their VI values are
//! libdragon's `vi_ntsc_p` preset (`src/vi.h` at e356bf3f).

use pinch64_core::{
    Access, AudioBatch, CartridgeImageError, ControllerState, EepromMode, ExecutionExit, GuestTime,
    Ipl3BootError, Machine, PhysicalAddress, RunRequest, SnapshotError, VirtualAddress,
};
use pinch64_host::{
    Accessory, CARTRIDGE_FIELD_BUDGET, CONTROLLER_PAK_BYTES, CartridgeField, CartridgeLoadError,
    CartridgeSession, CartridgeSnapshot, GameBoyCartridge, Halt, LaunchHardware, RestoreError,
};

#[path = "cartridge/pak_change.rs"]
mod pak_change;

#[cfg(feature = "rdp")]
#[path = "cartridge/pending_memory.rs"]
mod pending_memory;

const COMPAT_IPL3: &[u8; 4096] =
    include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
/// The compatibility IPL3 copies the payload here and jumps to its start.
const SEGMENT: u32 = 0x400;
const EXCHANGE: u32 = 0x800;
const POLL_FRAME: u32 = 0xa00;
const REPLY: u32 = 0xa40;
const BUTTONS: u32 = 0xa80;
const RDP_LIST: u32 = 0xb00;
const SRAM_RECORD: u32 = 0xc00;
/// Controller Pak frames: status, read and write, 64 bytes each.
const PAK_FRAMES: u32 = 0xc40;
/// The Controller Pak byte the pak counter adds one to: the first byte of
/// its last 32-byte block, whose address CRC5 is 0x0c (N64brew Joybus rev.
/// 5942, as `cartridge_controller_pak.rs` in pinch64-core checks).
const PAK_COUNTER: usize = 0x7fe0;
/// Incremented by the syscall handler.
const SYSCALLS: u32 = 0xa90;
const SYSCALL: u32 = 0x0000_000c;
const PAYLOAD_END: u32 = 0xd00;
const FB: u32 = 0x0010_0000;
/// The PCM buffer the audio guest writes and plays, `PCM_FRAMES` long.
const PCM: u32 = 0x2000;
const PCM_FRAMES: u32 = 1000;
// The guest loads the buffer length as a 16-bit immediate, and the buffer
// must not end on a 0x2000 page, where the AI's delayed address carry acts.
const _: () = assert!(4 * PCM_FRAMES <= 0xffff && !(PCM + 4 * PCM_FRAMES).is_multiple_of(0x2000));
/// AI_DACRATE 1520: 48,681,818 / (1520 + 1), about 32,006 Hz.
const PCM_DACRATE: u32 = 1520;
const SRAM_32K: u8 = 0x30;

/// A guest program: code from `SEGMENT`, then data at fixed physical addresses.
#[derive(Default)]
struct Guest {
    code: Vec<u32>,
    data: Vec<(u32, Vec<u32>)>,
    save_code: Option<u8>,
}

fn kseg0(physical: u32) -> u32 {
    0x8000_0000 | physical
}

/// `lui`/`ori` of `value` into t1, then `sw t1, offset(t0)`.
fn store(offset: u32, value: u32) -> [u32; 3] {
    [
        0x3c09_0000 | value >> 16,
        0x3529_0000 | value & 0xffff,
        0xad09_0000 | offset,
    ]
}

/// Exchange the PIF frame at RDRAM `a0` and store the reply at `REPLY`.
fn exchange_routine() -> Vec<u32> {
    vec![
        0x3c08_a480, // t0 = SI
        0xad04_0000, // SI_DRAM_ADDR = a0
        0x3c0a_1fc0,
        0x354a_07c0, // t2 = PIF RAM
        0xad0a_0010, // SI_PIF_ADDR_WR64B
        0x8d09_0018, // poll SI busy bits
        0x3129_0003,
        0x1520_fffd,
        0,
        0xad00_0018,         // acknowledge SI
        0x3409_0000 | REPLY, // t1 = reply buffer
        0xad09_0000,         // SI_DRAM_ADDR
        0xad0a_0004,         // SI_PIF_ADDR_RD64B
        0x8d09_0018,         // poll SI busy bits
        0x3129_0003,
        0x1520_fffd,
        0,
        0xad00_0018, // acknowledge SI
        0x03e0_0008, // jr ra
        0,
    ]
}

/// One PIF frame for channel 0: `packet`, `reply` bytes, the end marker and
/// the PIF configure bit, as big-endian words.
fn pif_frame(packet: &[u8], reply: usize) -> Vec<u32> {
    let mut frame = [0; 64];
    frame[..packet.len()].copy_from_slice(packet);
    frame[packet.len() + reply] = 0xfe;
    frame[63] = 1;
    frame
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_be_bytes)
        .collect()
}

impl Guest {
    /// Program the VI for a 640-pixel 16-bit NTSC progressive image at `FB`.
    fn video(mut self) -> Self {
        self.code.push(0x3c08_a440); // lui t0, VI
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
            // Pixel advance 3, antialiasing off (replicate), 16-bit type.
            (0x00, 0x3302),
        ] {
            self.code.extend(store(offset, value));
        }
        self
    }

    /// Fill the whole framebuffer with red through a guest RDP submission.
    fn fill_red(self) -> Self {
        self.fill(0xf801_f801)
    }

    /// Fill the whole framebuffer with a pair of RGBA 5/5/5/1 pixels through a
    /// guest RDP submission.
    fn fill(mut self, color: u32) -> Self {
        let list = [
            0x3f10_027f, // SET_COLOR_IMAGE RGBA 16-bit, width 640
            FB,
            0x2d00_0000, // SET_SCISSOR (0, 0) to (639.0, 240.0)
            0x009f_c3c0,
            0x2f30_0000, // SET_OTHER_MODES, FILL cycle
            0,
            0x3700_0000, // SET_FILL_COLOR
            color,
            0x369f_c3bc, // FILL_RECTANGLE (0, 0) to (639, 239)
            0,
            0x2900_0000, // SYNC_FULL
            0,
        ];
        self.code.push(0x3c08_a410); // lui t0, DPC
        self.code.extend(store(0x00, RDP_LIST)); // DPC_START
        self.code
            .extend(store(0x04, RDP_LIST + 4 * list.len() as u32)); // DPC_END
        self.data.push((RDP_LIST, list.to_vec()));
        self
    }

    /// Copy an eight-byte record to the first SRAM bytes with PI DMA.
    fn write_sram(mut self) -> Self {
        self.save_code = Some(SRAM_32K);
        self.code.extend([
            0x3c08_a460,               // lui t0, PI
            0x3c09_0800,               // t1 = SRAM, PI address 0x0800_0000
            0x340a_0000 | SRAM_RECORD, // t2 = RDRAM record
            0xad0a_0000,               // PI_DRAM_ADDR
            0xad09_0004,               // PI_CART_ADDR
            0x340b_0007,               // eight bytes minus one
            0xad0b_0008,               // PI_RD_LEN copies RDRAM to SRAM
            0x8d0c_0010,               // poll PI_STATUS.DMA_BUSY
            0x318c_0001,
            0x1580_fffd,
            0,
            0x340c_0002,
            0xad0c_0010, // clear the PI interrupt
        ]);
        self.data
            .push((SRAM_RECORD, vec![0x1023_4567, 0x89ab_cdef]));
        self
    }

    /// Loop forever, reading controller 1 through the PIF and storing the
    /// four reply bytes at `BUTTONS`.
    fn poll_controller(mut self) -> Self {
        let jal = 0x0c00_0000 | kseg0(EXCHANGE) >> 2 & 0x03ff_ffff;
        let top = self.code.len();
        self.code.extend([
            0x3c0d_a000, // t5 = uncached RDRAM
            jal,
            0x3404_0000 | POLL_FRAME,  // a0 = frame
            0x89ae_0000 | (REPLY + 3), // lwl t6, reply byte 3
            0x99ae_0000 | (REPLY + 6), // lwr t6, reply byte 6
            0xadae_0000 | BUTTONS,     // sw t6, BUTTONS
        ]);
        let back = top as i32 - self.code.len() as i32 - 1;
        self.code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
        self.data.push((EXCHANGE, exchange_routine()));
        // Channel 0: send one byte, receive four, command 0x01 (read
        // buttons), then the end marker and the PIF configure bit.
        let mut frame = vec![0x0104_0100, 0x0000_00fe];
        frame.resize(15, 0);
        frame.push(1);
        self.data.push((POLL_FRAME, frame));
        self
    }

    /// Poll all four controller ports each loop, leaving the reply at `REPLY`.
    fn poll_four_controllers(mut self) -> Self {
        let jal = 0x0c00_0000 | kseg0(EXCHANGE) >> 2 & 0x03ff_ffff;
        // Complete one exchange before the short first VI field.
        let poll = [jal, 0x3404_0000 | POLL_FRAME]; // a0 = frame
        self.code.extend(poll);
        self = self.video();
        let top = self.code.len();
        self.code.extend(poll);
        let back = top as i32 - self.code.len() as i32 - 1;
        self.code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
        self.data.push((EXCHANGE, exchange_routine()));
        // Ports 1–4: send one byte, receive four, command 0x01 (read
        // buttons); then the end marker and the PIF configure bit.
        let mut bytes = [0u8; 64];
        for packet in bytes[..28].as_chunks_mut::<7>().0 {
            packet[..3].copy_from_slice(&[1, 4, 1]);
        }
        bytes[28] = 0xfe;
        bytes[63] = 1;
        let frame = bytes.as_chunks::<4>().0.iter().copied();
        self.data
            .push((POLL_FRAME, frame.map(u32::from_be_bytes).collect()));
        self
    }

    /// Ask controller 1 for its status, read the Controller Pak block at
    /// `PAK_COUNTER`, and write it back with its first byte plus one and the
    /// rest zero.
    fn pak_counter(mut self) -> Self {
        let jal = 0x0c00_0000 | kseg0(EXCHANGE) >> 2 & 0x03ff_ffff;
        let (status, read, write) = (PAK_FRAMES, PAK_FRAMES + 0x40, PAK_FRAMES + 0x80);
        self.code.extend([
            0x3c0d_a000, // t5 = uncached RDRAM
            jal,
            0x3404_0000 | status, // a0 = frame
            jal,
            0x3404_0000 | read,
            0x91ae_0000 | (REPLY + 5), // lbu t6, the block's first byte
            0x25ce_0001,               // addiu t6, t6, 1
            0xa1ae_0000 | (write + 5), // sb t6, into the write frame
            jal,
            0x3404_0000 | write,
        ]);
        self.data.push((EXCHANGE, exchange_routine()));
        // Status; read 32 bytes plus their CRC; write 32 bytes, reply CRC.
        let mut frames = pif_frame(&[1, 3, 0], 3);
        frames.extend(pif_frame(&[3, 33, 2, 0x7f, 0xec], 33));
        let mut write = [0; 37];
        write[..5].copy_from_slice(&[35, 1, 3, 0x7f, 0xec]);
        frames.extend(pif_frame(&write, 1));
        self.data.push((PAK_FRAMES, frames));
        self
    }

    /// Query controller status, then start a Rumble Pak's motor by writing
    /// 32 bytes of 1 to 0xc000 (CRC5 0x1b), as libultra `osMotorStart` does.
    fn rumble_on(self) -> Self {
        self.rumble_on_port(0)
    }

    /// [`Self::rumble_on`] for the controller in port `port + 1`: a zero byte
    /// skips each earlier Joybus channel.
    fn rumble_on_port(mut self, port: usize) -> Self {
        let jal = 0x0c00_0000 | kseg0(EXCHANGE) >> 2 & 0x03ff_ffff;
        let (status, motor) = (PAK_FRAMES, PAK_FRAMES + 0x40);
        self.code.extend([
            jal,
            0x3404_0000 | status, // a0 = frame
            jal,
            0x3404_0000 | motor,
        ]);
        self.data.push((EXCHANGE, exchange_routine()));
        let skip = vec![0; port];
        let mut frames = pif_frame(&[&skip[..], &[1, 3, 0]].concat(), 3);
        let mut write = [1; 37];
        write[..5].copy_from_slice(&[35, 1, 3, 0xc0, 0x1b]);
        frames.extend(pif_frame(&[&skip[..], &write].concat(), 1));
        self.data.push((PAK_FRAMES, frames));
        self
    }

    /// Store `handler` at the general exception vector through uncached
    /// RDRAM, before the guest takes an exception.
    fn handler(mut self, handler: &[u32]) -> Self {
        self.code.push(0x3c08_a000); // lui t0, uncached RDRAM
        for (index, &word) in handler.iter().enumerate() {
            self.code.extend(store(0x180 + 4 * index as u32, word));
        }
        self
    }

    /// A handler that counts syscalls at `SYSCALLS` and returns after one.
    fn counting_handler(self) -> Self {
        self.handler(&[
            0x401a_7000,            // mfc0 k0, EPC
            0x275a_0004,            // addiu k0, k0, 4
            0x409a_7000,            // mtc0 k0, EPC
            0x3c1b_a000,            // lui k1, uncached RDRAM
            0x8f6f_0000 | SYSCALLS, // lw t7, count
            0x25ef_0001,            // addiu t7, t7, 1
            0xaf6f_0000 | SYSCALLS, // sw t7, count
            0x4200_0018,            // eret
        ])
    }

    /// Fill the whole framebuffer at `FB` with green through CPU stores.
    #[cfg(feature = "rdp")]
    fn cpu_fill_green(mut self) -> Self {
        self.code.extend([
            0x3c09_a010, // t1 = uncached FB
            0x3c0a_a014, // t2 = FB + 640 x 240 x 2 bytes
            0x354a_b000, //    = 0xa014_b000
            0x3c0b_07c1, // t3 = two green RGBA 5/5/5/1 pixels
            0x356b_07c1,
            0xad2b_0000, // loop: sw t3, 0(t1)
            0x2529_0004, // addiu t1, t1, 4
            0x152a_fffd, // bne t1, t2, loop
            0,
        ]);
        self
    }

    /// Write a stereo ramp of `PCM_FRAMES` frames at `PCM`, then keep the
    /// AI fed with it forever: queue the buffer whenever AI_STATUS is not
    /// full. Ends the program, like `idle`.
    fn play_pcm(mut self) -> Self {
        self.code.extend([
            0x3c09_a000 | PCM >> 16, // t1 = uncached PCM
            0x3529_0000 | PCM & 0xffff,
            0x340a_0000 | (4 * PCM_FRAMES), // t2 = PCM end
            0x012a_5021,                    // addu t2, t1, t2
            0x3c0b_0102,                    // t3 = first frame, left 0x0102
            0x356b_0304,                    //      right 0x0304
            0x3c0c_0003,                    // t4 = per-frame step
            0x358c_0007,
            0xad2b_0000, // fill: sw t3, 0(t1)
            0x016c_5821, // addu t3, t3, t4
            0x2529_0004, // addiu t1, t1, 4
            0x152a_fffc, // bne t1, t2, fill
            0,
            0x3c08_a450, // t0 = AI
        ]);
        for (offset, value) in [(0x10, PCM_DACRATE), (0x14, 15), (0x08, 1)] {
            self.code.extend(store(offset, value));
        }
        self.code.extend([
            0x8d0d_000c, // feed: lw t5, AI_STATUS
            0x05a0_fffe, // bltz t5, feed (full)
            0,
        ]);
        self.code.extend(store(0x00, PCM));
        self.code.extend(store(0x04, 4 * PCM_FRAMES));
        self.code.extend([0x1000_fff6, 0]); // b feed
        self
    }

    fn idle(mut self) -> Self {
        self.code.extend([0x1000_ffff, 0]); // beq zero, zero, self
        self
    }

    fn image(&self) -> Vec<u8> {
        let mut payload = self.code.clone();
        assert!(SEGMENT + 4 * payload.len() as u32 <= EXCHANGE);
        let mut data: Vec<_> = self.data.iter().collect();
        data.sort_by_key(|(address, _)| *address);
        for (address, words) in data {
            let start = ((address - SEGMENT) / 4) as usize;
            assert!(payload.len() <= start, "data at {address:#x} overlaps");
            payload.resize(start, 0);
            payload.extend(words);
        }
        payload.resize(((PAYLOAD_END - SEGMENT) / 4) as usize, 0);
        let mut rom = COMPAT_IPL3.to_vec();
        rom[0x10..0x14].copy_from_slice(&(4 * payload.len() as u32).to_be_bytes());
        if let Some(code) = self.save_code {
            rom[0x3c..0x40].copy_from_slice(&[b'E', b'D', b'E', code]);
        }
        rom.extend(payload.into_iter().flat_map(u32::to_be_bytes));
        rom
    }

    /// Append raw code words.
    fn tap(mut self, append: impl FnOnce(&mut Vec<u32>)) -> Self {
        append(&mut self.code);
        self
    }

    fn boot(&self) -> CartridgeSession {
        CartridgeSession::boot(self.image(), None).unwrap()
    }
}

fn session_ticks(session: &CartridgeSession) -> u64 {
    session.machine().observe_cpu().time.ticks()
}

#[test]
fn only_a_size_that_no_cartridge_has_may_be_cut_off() {
    let game = Guest::default().idle().image();
    for (size, cut_off) in [
        (4 << 20, false),
        (12 << 20, false),
        ((4 << 20) - 4, true),
        ((2 << 20) + (64 << 10), true),
    ] {
        let mut bytes = game.clone();
        bytes.resize(size, 0xff);
        let image = pinch64_core::CartridgeImage::from_bytes(bytes).unwrap();
        // Either size boots and plays.
        let mut session =
            CartridgeSession::boot_image(image, None, LaunchHardware::default(), None).unwrap();
        session.run_field(ControllerState::default());
        assert!(session.halted().is_none());
        assert_eq!(session.may_be_cut_off(), cut_off, "{size}");
    }
}

#[test]
fn only_a_session_to_play_starts_changed_boot_code_and_resets_it() {
    let good = Guest::default().write_sram().idle().image();
    let mut hack = good.clone();
    // After the end of the IPL3's code.
    hack[0xf80] ^= 1;
    let image = |bytes: &[u8]| pinch64_core::CartridgeImage::from_bytes(bytes.to_vec()).unwrap();
    let hardware = LaunchHardware::default();
    assert!(matches!(
        CartridgeSession::boot_image(image(&hack), None, hardware, None),
        Err(CartridgeLoadError::Boot(
            Ipl3BootError::ChecksumMismatch { .. }
        ))
    ));

    let play = |bytes: &[u8]| {
        CartridgeSession::boot_image_to_play(image(bytes), None, hardware, None).unwrap()
    };
    let mut session = play(&hack);
    assert!(session.has_changed_boot_code());
    assert_eq!(session.cartridge_sha256(), image(&hack).sha256());
    let run = |session: &mut CartridgeSession| {
        for _ in 0..4 {
            session.run_field(ControllerState::default());
        }
        assert!(session.halted().is_none());
        session.save().unwrap().to_vec()
    };
    let saved = run(&mut session);
    let blank = play(&hack).save().unwrap().to_vec();
    assert_ne!(saved, blank);
    session.reset();
    assert_eq!(session.save().unwrap(), saved);
    session.reset_with_save(blank.into()).unwrap();
    assert_eq!(run(&mut session), saved);

    // An IPL3 that a CIC accepts starts the same either way.
    let known = play(&good);
    assert!(!known.has_changed_boot_code());
    let strict = CartridgeSession::boot_image(image(&good), None, hardware, None).unwrap();
    assert_eq!(
        known.machine().state_digest(),
        strict.machine().state_digest()
    );
}

#[test]
fn boot_rejects_images_and_saves_the_core_rejects() {
    let image = Guest::default().idle().image();
    assert!(matches!(
        CartridgeSession::boot(image[..0x800].to_vec(), None),
        Err(CartridgeLoadError::Image(
            CartridgeImageError::TruncatedBootArea
        ))
    ));
    let mut modified = image.clone();
    modified[0x40] ^= 1;
    assert!(matches!(
        CartridgeSession::boot(modified, None),
        Err(CartridgeLoadError::Boot(
            Ipl3BootError::ChecksumMismatch { .. }
        ))
    ));
    assert!(matches!(
        CartridgeSession::boot(image, Some(vec![0; 32].into())),
        Err(CartridgeLoadError::Boot(Ipl3BootError::SaveNotDeclared))
    ));
    let saving = Guest::default().write_sram().idle().image();
    assert!(matches!(
        CartridgeSession::boot(saving, Some(vec![0; 16 * 1024].into())),
        Err(CartridgeLoadError::Boot(Ipl3BootError::SaveSizeMismatch {
            expected: 32768,
            actual: 16384
        }))
    ));
}

#[test]
fn byte_swapped_dump_has_the_same_identity() {
    let image = Guest::default().idle().image();
    let swapped: Vec<u8> = image
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|&[high, low]| [low, high])
        .collect();
    let session = CartridgeSession::boot(image, None).unwrap();
    let from_swapped = CartridgeSession::boot(swapped, None).unwrap();
    assert_eq!(session.cartridge_sha256(), from_swapped.cartridge_sha256());
}

#[test]
fn fields_follow_the_ntsc_video_clock() {
    let video = Guest::default().video();
    let after_h_sync = video.code.iter().position(|&op| op == 0xad09_001c).unwrap() + 1;
    check_ntsc_field_clock(video);

    // Several blank lines between H_SYNC and CTRL leave the result relative
    // to the CTRL store, whatever the free-running blank phase was.
    let mut delayed = Guest::default().video();
    delayed.code.splice(
        after_h_sync..after_h_sync,
        [
            0x340b_1000, // ori t3, zero, 4096
            0x256b_ffff, // addiu t3, t3, -1
            0x1560_fffe, // bnez t3, -2
            0,
        ],
    );
    check_ntsc_field_clock(delayed);
}

fn check_ntsc_field_clock(guest: Guest) {
    // Ceiling conversion from 48,681,818 Hz video clocks to 93.75 MHz ticks.
    let ticks = |clocks: u64| (clocks * 93_750_000).div_ceil(48_681_818);
    // Measure only the CTRL store's tick on a copy of the boot state.
    // The actual host session runs uninterrupted from the handoff.
    let after_ctrl = guest.code.len();
    let mut session = guest.idle().boot();
    let mut probe = Machine::new(VirtualAddress(0));
    probe.restore_owned(session.machine().snapshot());
    let pc = 0xffff_ffff_8000_0000 + u64::from(SEGMENT) + 4 * after_ctrl as u64;
    let stop = probe.run(RunRequest {
        stop_at: Some(VirtualAddress(pc)),
        instruction_budget: CARTRIDGE_FIELD_BUDGET,
        event_at: None,
    });
    assert_eq!(stop.exit, ExecutionExit::ReachedPc);
    let activated = probe.observe_cpu().time.ticks();
    // CTRL enables the blank VI in the tick before `activated`, at the
    // last video clock whose tick precedes it. That starts line 0, which
    // lasts H_SYNC + 1 = 3094 clocks (Accu64 #1233).
    let store = (0..)
        .take_while(|&clocks| ticks(clocks) < activated)
        .last()
        .unwrap();
    let line_one = store + 3094;
    // Line 1 uses H_SYNC_LEAP. Half-line 37 selects line 18.
    const TO_IMAGE: u64 = 3093 + 16 * 3094;
    const FIELD: u64 = 3093 + 262 * 3094;
    let start = line_one + TO_IMAGE;
    for field in 0..4 {
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        assert_eq!(session_ticks(&session), ticks(start + field * FIELD));
        // VI_V_CURRENT reports the half-line of the image's first line.
        assert_eq!(session.machine().video_registers().unwrap()[4], 36);
    }
}

#[test]
fn blank_video_ends_each_request_at_the_budget() {
    let mut session = Guest::default().idle().boot();
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::NoField
    );
    // The budget counts retirements. The first request also spends the
    // IPL3's memory stall ticks; the cached idle loop that follows stalls
    // for none, so each later request lasts exactly the budget.
    let first = session_ticks(&session);
    assert!(first > CARTRIDGE_FIELD_BUDGET, "{first}");
    for request in 1..3 {
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::NoField
        );
        assert_eq!(
            session_ticks(&session),
            first + request * CARTRIDGE_FIELD_BUDGET
        );
    }
}

#[test]
fn guest_reads_the_input_held_for_each_field() {
    let mut session = Guest::default().video().poll_controller().boot();
    for input in [
        ControllerState {
            buttons: 0x8129,
            x: -93,
            y: 70,
        },
        ControllerState {
            buttons: 0x0410,
            x: 127,
            y: -128,
        },
    ] {
        let requested = session_ticks(&session);
        assert_eq!(session.run_field(input), CartridgeField::Field);
        let sample = session.machine().last_controller_sample().unwrap();
        assert!(sample.ticks() >= requested);
        let [high, low] = input.buttons.to_be_bytes();
        assert_eq!(
            session.machine().observe_bytes(PhysicalAddress(BUTTONS), 4),
            Some([high, low, input.x as u8, input.y as u8].as_slice())
        );
    }
}

#[test]
fn each_port_reads_the_input_held_for_it_and_empty_ports_answer_no_device() {
    let mut session = Guest::default().poll_four_controllers().boot();
    let port_1 = ControllerState {
        buttons: 0x8000,
        x: 3,
        y: -3,
    };
    let port_3 = ControllerState {
        buttons: 0x0020,
        x: -64,
        y: 100,
    };
    assert_eq!(
        session.run_field_with_controllers(port_1, [None, Some(port_3), None]),
        CartridgeField::Field
    );
    let reply = session
        .machine()
        .observe_bytes(PhysicalAddress(REPLY), 28)
        .unwrap()
        .to_vec();
    assert_eq!(
        reply,
        [
            1, 4, 1, 0x80, 0, 3, 0xfd, // port 1
            1, 0x84, 1, 0, 0, 0, 0, // port 2: No Device, buffer untouched
            1, 4, 1, 0, 0x20, 0xc0, 100, // port 3
            1, 0x84, 1, 0, 0, 0, 0, // port 4
        ]
    );

    // `run_field` leaves ports 2–4 empty again.
    assert_eq!(session.run_field(port_1), CartridgeField::Field);
    let reply = session
        .machine()
        .observe_bytes(PhysicalAddress(REPLY), 28)
        .unwrap();
    assert_eq!(reply[15], 0x84);
}

#[test]
fn reset_and_reboot_keep_the_committed_save() {
    let guest = Guest::default().write_sram().video().idle();
    let mut session = guest.boot();
    let blank = session.save().unwrap().to_vec();
    assert_eq!(blank.len(), 32 * 1024);
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::Field
    );
    let committed = session.save().unwrap().to_vec();
    let record = [0x10, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
    assert_eq!(committed[..8], record);
    assert!(committed[8..].iter().all(|&byte| byte == blank[8]));

    session.reset();
    assert_eq!(session_ticks(&session), 0);
    assert_eq!(session.save(), Some(committed.as_slice()));
    let rebooted = CartridgeSession::boot(guest.image(), Some(committed.clone().into())).unwrap();
    assert_eq!(rebooted.save(), Some(committed.as_slice()));
    assert_eq!(
        rebooted.machine().state_digest(),
        session.machine().state_digest()
    );
}

#[test]
fn reset_with_save_boots_with_those_bytes_or_changes_nothing() {
    let guest = Guest::default().write_sram().video().idle();
    let mut session = guest.boot();
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::Field
    );
    let before = session.machine().state_digest();
    // The board declares 32 KiB, so 16 KiB is refused without a change.
    assert!(matches!(
        session.reset_with_save(vec![0; 16 * 1024].into()),
        Err(CartridgeLoadError::Boot(Ipl3BootError::SaveSizeMismatch {
            expected: 32768,
            actual: 16384
        }))
    ));
    assert_eq!(session.machine().state_digest(), before);

    let loaded: Box<[u8]> = (0..32 * 1024).map(|i| (i % 251) as u8).collect();
    session.reset_with_save(loaded.clone()).unwrap();
    assert_eq!(session_ticks(&session), 0);
    assert_eq!(session.save(), Some(&loaded[..]));
    let booted = CartridgeSession::boot(guest.image(), Some(loaded)).unwrap();
    assert_eq!(
        booted.machine().state_digest(),
        session.machine().state_digest()
    );

    let plain = Guest::default().idle().boot();
    let mut plain_after = Guest::default().idle().boot();
    assert!(matches!(
        plain_after.reset_with_save(vec![0; 32].into()),
        Err(CartridgeLoadError::Boot(Ipl3BootError::SaveNotDeclared))
    ));
    assert_eq!(
        plain_after.machine().state_digest(),
        plain.machine().state_digest()
    );
}

#[test]
fn restoring_a_snapshot_replays_the_same_fields() {
    let mut session = Guest::default().video().poll_controller().boot();
    let input = ControllerState {
        buttons: 0x1000,
        x: 5,
        y: -5,
    };
    assert_eq!(session.run_field(input), CartridgeField::Field);
    let snapshot = session.snapshot().unwrap();
    let bytes = snapshot.to_bytes();
    {
        let (first, second) = session.encoded_snapshot_parts().unwrap();
        assert!(bytes.starts_with(&first));
        assert!(bytes[first.len()..] == second);
    }
    let digests: Vec<_> = (0..2)
        .map(|_| {
            assert_eq!(session.run_field(input), CartridgeField::Field);
            session.machine().state_digest()
        })
        .collect();
    session.restore(&snapshot).unwrap();
    for &digest in &digests {
        assert_eq!(session.run_field(input), CartridgeField::Field);
        assert_eq!(session.machine().state_digest(), digest);
    }

    // Persistent bytes continue the same way in another session.
    let mut other = Guest::default().video().poll_controller().boot();
    let decoded = CartridgeSnapshot::from_bytes(&bytes, &other).unwrap();
    assert_eq!(decoded.to_bytes(), bytes);
    other.restore(&decoded).unwrap();
    for digest in digests {
        assert_eq!(other.run_field(input), CartridgeField::Field);
        assert_eq!(other.machine().state_digest(), digest);
    }
    // The unrendered header ends after tag, flags, the cheats byte and
    // length. Earlier envelopes (v1 without the header checksum, v2 over a
    // SHA-256 core trailer, v3 without an EEPROM mode, v4 without cheats)
    // are explicitly incompatible.
    assert_eq!(&bytes[..30], b"pinch64/cartridge-snapshot/v5\0");
    assert_eq!(bytes[32], 0, "no cheats");
    let mut v4 = bytes.clone();
    v4[..30].copy_from_slice(b"pinch64/cartridge-snapshot/v4\0");
    v4.remove(32);
    let mut v3 = bytes.clone();
    v3[..30].copy_from_slice(b"pinch64/cartridge-snapshot/v3\0");
    let mut v2 = bytes.clone();
    v2[..30].copy_from_slice(b"pinch64/cartridge-snapshot/v2\0");
    let mut v1 = bytes.clone();
    v1[..30].copy_from_slice(b"pinch64/cartridge-snapshot/v1\0");
    v1.drain(41..73);
    for old in [v1, v2, v3, v4] {
        assert_eq!(
            CartridgeSnapshot::from_bytes(&old, &other).err(),
            Some(RestoreError::State(SnapshotError::Incompatible))
        );
    }
    // The header checksum covers the core's CRC-32 trailer, the last 4 bytes.
    let mut trailer = bytes.clone();
    *trailer.last_mut().unwrap() ^= 1;
    assert_eq!(
        CartridgeSnapshot::from_bytes(&trailer, &other).err(),
        Some(RestoreError::State(SnapshotError::InvalidState))
    );
    let mut damaged = bytes.clone();
    damaged[41] ^= 1; // the header checksum
    assert_eq!(
        CartridgeSnapshot::from_bytes(&damaged, &other).err(),
        Some(RestoreError::State(SnapshotError::InvalidState))
    );
    let mut padded = bytes.clone();
    padded.resize(bytes.len() + 100, 0);
    assert!(CartridgeSnapshot::from_bytes(&padded, &other).is_ok());
    *padded.last_mut().unwrap() = 1;
    assert_eq!(
        CartridgeSnapshot::from_bytes(&padded, &other).err(),
        Some(RestoreError::State(SnapshotError::InvalidState))
    );
    let mut changed = bytes.clone();
    changed[30] = 1; // the Expansion Pak bit after the 30-byte tag
    assert_eq!(
        CartridgeSnapshot::from_bytes(&changed, &other).err(),
        Some(RestoreError::OtherHardware)
    );
    let mut other_image = Guest::default().video().boot();
    assert_eq!(
        CartridgeSnapshot::from_bytes(&bytes, &other_image).err(),
        Some(RestoreError::State(SnapshotError::Incompatible))
    );
    assert_eq!(
        other_image.restore(&snapshot),
        Err(RestoreError::OtherCartridge)
    );
}

/// The PCM `take_audio` returns after each of `fields` fields.
fn pcm_fields(session: &mut CartridgeSession, fields: usize) -> Vec<Vec<AudioBatch>> {
    (0..fields)
        .map(|_| {
            assert_eq!(
                session.run_field(ControllerState::default()),
                CartridgeField::Field
            );
            session.take_audio()
        })
        .collect()
}

#[test]
fn a_playing_guest_delivers_its_pcm_field_by_field() {
    let mut session = Guest::default().video().play_pcm().boot();
    let fields = pcm_fields(&mut session, 4);
    let played: Vec<[i16; 2]> = fields
        .iter()
        .flatten()
        .flat_map(|batch| {
            assert_eq!(batch.clock_hz, 48_681_818);
            assert_eq!(u32::from(batch.clocks_per_sample), PCM_DACRATE + 1);
            assert!(!batch.incomplete);
            batch.samples.iter().copied()
        })
        .collect();
    // One batch per field at the one rate, about 535 frames at the
    // ~59.83 Hz field this VI program sets, after the first field, which
    // also ran the boot.
    for field in &fields[1..] {
        assert_eq!(field.len(), 1);
        assert!(
            (520..=550).contains(&field[0].samples.len()),
            "{}",
            field[0].samples.len()
        );
    }
    // The ramp, frame after frame, wrapping at the buffer end.
    let ramp = |frame: u32| {
        let frame = frame % PCM_FRAMES;
        [(0x0102 + 3 * frame) as i16, (0x0304 + 7 * frame) as i16]
    };
    assert!(played.len() > PCM_FRAMES as usize, "{}", played.len());
    for (frame, sample) in played.iter().enumerate() {
        assert_eq!(*sample, ramp(frame as u32), "frame {frame}");
    }
}

#[test]
fn restoring_a_snapshot_replays_the_same_pcm() {
    let mut session = Guest::default().video().play_pcm().boot();
    pcm_fields(&mut session, 2);
    let snapshot = session.snapshot().unwrap();
    let continuation = pcm_fields(&mut session, 4);
    assert!(continuation.iter().all(|field| !field.is_empty()));
    session.restore(&snapshot).unwrap();
    assert_eq!(pcm_fields(&mut session, 4), continuation);

    // PCM produced after the snapshot but not yet taken belongs to the
    // abandoned timeline: a restore leaves only what the snapshot held.
    session.restore(&snapshot).unwrap();
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::Field
    );
    session.restore(&snapshot).unwrap();
    assert_eq!(session.take_audio(), Vec::new());
    assert_eq!(pcm_fields(&mut session, 4), continuation);

    // A snapshot taken with PCM still untaken holds that PCM: the restored
    // session delivers it, then continues as before.
    session.restore(&snapshot).unwrap();
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::Field
    );
    let pending = session.snapshot().unwrap();
    let held = session.take_audio();
    assert_eq!(held, continuation[0]);
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::Field
    );
    session.restore(&pending).unwrap();
    assert_eq!(session.take_audio(), held);
    assert_eq!(pcm_fields(&mut session, 3), continuation[1..]);
}

#[test]
fn drawing_without_a_renderer_halts_until_reset() {
    let mut session = Guest::default().video().fill_red().idle().boot();
    let unsupported = |field: &CartridgeField| {
        matches!(
            field,
            CartridgeField::Halted(Halt::Machine(ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a410_0004),
                access: Access::Store,
            }))
        )
    };
    let halted = session.run_field(ControllerState::default());
    assert!(unsupported(&halted), "{halted:?}");
    let at = session_ticks(&session);
    let again = session.run_field(ControllerState::default());
    assert_eq!(again, halted);
    assert_eq!(session_ticks(&session), at);
    // A refused save leaves the halt in place too.
    assert!(session.reset_with_save(vec![0; 32].into()).is_err());
    assert_eq!(session.run_field(ControllerState::default()), halted);
    assert_eq!(session_ticks(&session), at);
    session.reset();
    assert_eq!(session_ticks(&session), 0);
    assert_eq!(session.run_field(ControllerState::default()), halted);
    assert_eq!(session_ticks(&session), at);
}

#[test]
fn guest_exception_handlers_run_inside_the_request() {
    let mut session = Guest::default()
        .video()
        .counting_handler()
        .tap(|code| code.extend([SYSCALL, SYSCALL]))
        .idle()
        .boot();
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::Field
    );
    assert_eq!(
        session.machine().observe_word(PhysicalAddress(SYSCALLS)),
        Some(2)
    );
}

#[test]
fn exceptions_count_against_a_blank_request() {
    // A loop that takes a syscall every iteration, with the VI blank.
    let mut session = Guest::default()
        .counting_handler()
        .tap(|code| code.extend([SYSCALL, 0x1000_fffe, 0]))
        .boot();
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::NoField
    );
    // The budget counts retirements, so memory stalls make the request
    // last longer than the budget in ticks.
    assert!(session_ticks(&session) > CARTRIDGE_FIELD_BUDGET);
    // Each iteration retires ten instructions (eight in the handler, the
    // branch and its delay slot; the syscall itself retires nothing), so at
    // most one delivery per ten ticks; well over ten thousand ran inside the
    // one request.
    let syscalls = session
        .machine()
        .observe_word(PhysicalAddress(SYSCALLS))
        .unwrap();
    assert!(
        (10_000..=CARTRIDGE_FIELD_BUDGET / 10).contains(&u64::from(syscalls)),
        "{syscalls}"
    );
}

#[test]
fn a_repeated_cop1_fault_advances_to_the_next_field_without_retiring() {
    const ADD: u32 = 0x4602_1000; // add.s f0, f2, f2
    let session = Guest::default()
        .video()
        .handler(&[ADD])
        .tap(|code| {
            code.extend([
                0x3c08_2400, // lui t0, CU1 | FR
                0x4088_6000, // mtc0 t0, Status
                0x3409_0001, // ori t1, zero, 1 (subnormal)
                0x4489_1000, // mtc1 t1, f2
                ADD,
            ])
        })
        .idle()
        .boot();
    check_repeated_fields(session);
}

#[test]
fn a_repeated_syscall_or_store_fault_advances_fields_without_retiring() {
    const STORE: u32 = 0xac00_0001; // sw zero, 1(zero), misaligned
    for fault in [SYSCALL, STORE] {
        let session = Guest::default()
            .video()
            .handler(&[fault])
            .tap(|code| code.push(fault))
            .idle()
            .boot();
        check_repeated_fields(session);
    }
}

fn check_repeated_fields(mut session: CartridgeSession) {
    let vector = VirtualAddress(0xffff_ffff_8000_0180);
    for _ in 0..2 {
        let before = session_ticks(&session);
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        assert_eq!(session.machine().observe_cpu().pc, vector);
        assert!(session_ticks(&session) > before);
    }
}

#[test]
fn an_exception_that_never_advances_time_or_retires_halts_the_session() {
    // No probe times this reserved function, so a handler that starts with
    // it re-enters at unchanged guest time.
    const RESERVED: u32 = 5;
    let mut session = Guest::default()
        .video()
        .handler(&[RESERVED])
        .tap(|code| code.push(RESERVED))
        .idle()
        .boot();
    let stalled =
        CartridgeField::Halted(Halt::Stalled(ExecutionExit::ReservedInstructionDelivered {
            word: RESERVED,
        }));
    assert_eq!(session.run_field(ControllerState::default()), stalled);
    let at = session_ticks(&session);
    assert_eq!(session.run_field(ControllerState::default()), stalled);
    assert_eq!(session_ticks(&session), at);
}

#[test]
fn restore_clears_a_halt_and_refuses_another_cartridge() {
    let mut session = Guest::default().video().fill_red().idle().boot();
    let boot = session.snapshot().unwrap();
    let halted = session.run_field(ControllerState::default());
    assert!(matches!(halted, CartridgeField::Halted(_)));
    let at = session_ticks(&session);

    let mut other = Guest::default().video().idle().boot();
    let digest = session.machine().state_digest();
    assert_eq!(
        session.restore(&other.snapshot().unwrap()),
        Err(RestoreError::OtherCartridge)
    );
    assert_eq!(session.machine().state_digest(), digest);

    // The restored boot runs again to the same stop instead of reporting
    // the earlier halt without running.
    session.restore(&boot).unwrap();
    assert_eq!(session_ticks(&session), 0);
    assert_eq!(session.run_field(ControllerState::default()), halted);
    assert_eq!(session_ticks(&session), at);
}

/// Stores a marker at 7 MiB and sends "ok" through the IS-Viewer.
fn expansion_and_viewer_guest() -> Guest {
    Guest::default()
        .tap(|code| {
            code.extend([
                0x3c08_a070, // lui t0, $a070 (uncached 7 MiB)
                0x3c09_1234, // lui t1, $1234
                0xad09_0000, // sw t1, 0(t0)
                0x3c08_b3ff, // lui t0, $b3ff (IS-Viewer)
                0x3c09_6f6b, // lui t1, "ok"
                0xad09_0020, // sw t1, $20(t0)
                0x3c0a_a460, // lui t2, PI
                0x8d4b_0010, // lw t3, PI_STATUS
                0x316b_0003, // andi t3, t3, 3
                0x1560_fffd, // bnez t3, the PI_STATUS load
                0,
                0x240c_0002, // addiu t4, zero, 2
                0xad0c_0014, // sw t4, $14(t0): send two bytes
            ]);
        })
        .idle()
}

#[test]
fn launch_hardware_adds_rdram_and_the_viewer_and_survives_reset() {
    let hardware = LaunchHardware {
        expansion_pak: true,
        is_viewer: true,
        ..LaunchHardware::default()
    };
    let image = expansion_and_viewer_guest().image();
    let mut session = CartridgeSession::boot_with_hardware(image.clone(), None, hardware).unwrap();
    assert_eq!(session.hardware(), hardware);
    for _ in 0..2 {
        // Discovering four devices keeps the IPL3 busy past the first request.
        for _ in 0..3 {
            assert_eq!(
                session.run_field(ControllerState::default()),
                CartridgeField::NoField
            );
        }
        assert_eq!(
            session.machine().observe_word(PhysicalAddress(0x0070_0000)),
            Some(0x1234_0000)
        );
        let output = session.take_is_viewer_output();
        assert_eq!(output.bytes, b"ok");
        session.reset();
        assert_eq!(session.hardware(), hardware);
    }

    // The default console has neither. No device answers at 7 MiB, so the
    // store is dropped, and no board receives the text.
    let mut base = CartridgeSession::boot(image, None).unwrap();
    for _ in 0..3 {
        assert_eq!(
            base.run_field(ControllerState::default()),
            CartridgeField::NoField
        );
    }
    assert_eq!(
        base.machine().observe_word(PhysicalAddress(0x0070_0000)),
        None
    );
    assert!(base.take_is_viewer_output().bytes.is_empty());
}

#[test]
fn eeprom_mode_is_part_of_reset_and_snapshot_identity() {
    let image = Guest {
        save_code: Some(0x20),
        ..Guest::default()
    }
    .idle()
    .image();
    let hardware = LaunchHardware {
        eeprom_mode: EepromMode::Buffered,
        ..LaunchHardware::default()
    };
    let mut timed = CartridgeSession::boot(image.clone(), None).unwrap();
    let mut buffered = CartridgeSession::boot_with_hardware(image, None, hardware).unwrap();
    assert_eq!(timed.save(), buffered.save());
    assert_eq!(timed.cartridge_sha256(), buffered.cartridge_sha256());
    let timed_state = timed.snapshot().unwrap();
    let buffered_state = buffered.snapshot().unwrap();
    let initial = buffered.machine().state_digest();
    for (target, other) in [(&mut timed, &buffered_state), (&mut buffered, &timed_state)] {
        let before = target.machine().state_digest();
        assert_eq!(target.restore(other), Err(RestoreError::OtherHardware));
        assert_eq!(
            target.restore_owned(other.clone()),
            Err(RestoreError::OtherHardware)
        );
        assert_eq!(
            CartridgeSnapshot::from_bytes(&other.to_bytes(), target).err(),
            Some(RestoreError::OtherHardware)
        );
        assert_eq!(target.machine().state_digest(), before);
    }

    buffered.reset();
    assert_eq!(buffered.machine().state_digest(), initial);
    let card = [0x56; CONTROLLER_PAK_BYTES];
    assert!(buffered.set_extra_accessory(1, Some(Accessory::ControllerPak(Box::new(card)))));
    let replacement = [0x6c; 2048];
    buffered.reset_with_save(Box::new(replacement)).unwrap();
    let digest = buffered.machine().state_digest();
    assert!(buffered.reset_with_save(Box::new([0; 512])).is_err());
    assert_eq!(buffered.machine().state_digest(), digest);
    let (header, payload) = buffered.encoded_snapshot_parts().unwrap();
    let state = CartridgeSnapshot::from_bytes(&[header, payload].concat(), &buffered).unwrap();
    buffered.reset_with_save(Box::new([0; 2048])).unwrap();
    buffered.restore_owned(state).unwrap();
    assert_eq!(buffered.hardware(), hardware);
    assert_eq!(buffered.machine().state_digest(), digest);
    assert_eq!(buffered.save(), Some(replacement.as_slice()));
    assert_eq!(buffered.extra_controller_pak(1), Some(&card));
}

#[test]
fn console_choices_bind_snapshot_and_reset_even_for_equal_capacity() {
    use pinch64_core::{ConsoleChoices, SaveChip, TvChoice};
    let image = expansion_and_viewer_guest().image();
    let boot = |save, tv| {
        CartridgeSession::boot_with_hardware(
            image.clone(),
            None,
            LaunchHardware {
                console: ConsoleChoices { save, tv },
                ..LaunchHardware::default()
            },
        )
        .unwrap()
    };
    let mut session = boot(SaveChip::LinearSram, TvChoice::Mpal);
    let expected = session.hardware();
    let state = session.snapshot().unwrap().to_bytes();
    assert_eq!(CartridgeSnapshot::written_by(&state).unwrap().1, expected);
    session.reset();
    assert_eq!(session.hardware(), expected);
    assert_eq!(session.save().unwrap().len(), 131072);
    let decoded = CartridgeSnapshot::from_bytes(&state, &session).unwrap();
    session.restore_owned(decoded).unwrap();
    for (save, tv) in [
        (SaveChip::FlashRam, TvChoice::Mpal),
        (SaveChip::LinearSram, TvChoice::Auto),
        (SaveChip::LinearSram, TvChoice::Pal),
    ] {
        assert!(matches!(
            CartridgeSnapshot::from_bytes(&state, &boot(save, tv)),
            Err(RestoreError::OtherHardware)
        ));
    }
}

#[test]
fn snapshots_restore_only_with_the_same_launch_hardware() {
    let image = expansion_and_viewer_guest().image();
    let expanded = LaunchHardware {
        expansion_pak: true,
        is_viewer: true,
        ..LaunchHardware::default()
    };
    let mut session = CartridgeSession::boot_with_hardware(image.clone(), None, expanded).unwrap();
    let start = session.snapshot().unwrap();
    for _ in 0..3 {
        session.run_field(ControllerState::default());
    }
    let digest = session.machine().state_digest();
    session.restore(&start).unwrap();
    for _ in 0..3 {
        session.run_field(ControllerState::default());
    }
    assert_eq!(session.machine().state_digest(), digest);

    let snapshot = session.snapshot().unwrap();
    let mut base = CartridgeSession::boot(image.clone(), None).unwrap();
    assert_eq!(base.restore(&snapshot), Err(RestoreError::OtherHardware));
    let viewer_only = LaunchHardware {
        expansion_pak: false,
        is_viewer: true,
        ..LaunchHardware::default()
    };
    let mut other = CartridgeSession::boot_with_hardware(image, None, viewer_only).unwrap();
    assert_eq!(
        session.restore(&other.snapshot().unwrap()),
        Err(RestoreError::OtherHardware)
    );
    assert_eq!(other.restore(&snapshot), Err(RestoreError::OtherHardware));
    assert_eq!(session.machine().state_digest(), digest);
}

#[cfg(feature = "rdp")]
mod rendered {
    use super::*;
    use pinch64_host::{RenderError, Renderer};

    #[test]
    fn guest_fill_reaches_ram_and_the_scanned_field() {
        let mut session = Guest::default().video().fill_red().idle().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        assert!(!session.attach_renderer(Renderer::new().unwrap()));
        assert!(session.snapshot().is_some());
        assert!(session.frame().is_none());
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        // Even and odd pixels hold the fill color halves.
        // Away from the scissor's right and lower bounds, whose inclusion
        // N64brew rev. 5947 leaves ambiguous (see pinch64-rdp's fill.rs).
        for pixel in [0, 1, 640 * 238 + 637] {
            assert_eq!(
                session
                    .machine()
                    .observe_bytes(PhysicalAddress(FB + 2 * pixel), 2),
                Some([0xf8, 0x01].as_slice())
            );
        }
        let frame = session.frame().unwrap();
        // Upstream's NTSC progressive canvas; only the upper five bits of
        // each channel are specified for 5-bit sources.
        assert_eq!((frame.width, frame.height), (640, 240));
        let [r, g, b, _] = frame.pixel(320, 120);
        assert_eq!([r >> 3, g >> 3, b >> 3], [31, 0, 0]);
    }

    #[test]
    fn rendering_while_vi_is_blank_reaches_the_first_field() {
        let mut guest = Guest::default().fill(0xf800_f801);
        let submit = guest.code.clone();
        let blank_wait = [
            0x3c0c_000b, // t4 = 750,000 iterations, three retirements each.
            0x358c_71b0,
            0x258c_ffff,
            0x1580_fffe,
            0,
        ];
        guest.code.extend(blank_wait);
        guest.code.push(0x3c08_a000); // Uncached RDRAM.
        guest.code.extend(store(RDP_LIST + 7 * 4, 0x003e_003f)); // Replace only the fill color.
        guest.code.extend(submit);
        guest.code.extend(blank_wait);
        let mut session = guest.video().idle().boot();
        let renderer = Renderer::new().unwrap();
        eprintln!("paraLLEl-RDP device: {}", renderer.rdp().device());
        assert!(session.attach_renderer(renderer));

        for expected in [[0xf8, 0x00, 0xf8, 0x01], [0x00, 0x3e, 0x00, 0x3f]] {
            assert_eq!(
                session.run_field(ControllerState::default()),
                CartridgeField::NoField
            );
            assert!(session.frame().is_none());
            let machine = session.machine();
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(FB), expected.len()),
                Some(expected.as_slice())
            );
            let mut hidden = [9; 4];
            assert!(machine.read_hidden_rdram_for_rdp(FB, &mut hidden));
            assert_eq!(hidden, [0, 3, 0, 3]);
        }

        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        let frame = session.frame().unwrap();
        assert_eq!((frame.width, frame.height), (640, 240));
        let [r, g, b, _] = frame.pixel(321, 120);
        assert_eq!([r >> 3, g >> 3, b >> 3], [0, 0, 31]);
    }

    #[test]
    fn the_fill_writes_hidden_rdram_into_the_machine() {
        // FILL stores each pixel's color LSB as both ninth bits of its halfword
        // (see pinch64-rdp's guest_submission.rs). Power-on hidden RDRAM has them set.
        let mut session = Guest::default().video().fill(0xf800_f801).idle().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        let mut hidden = [0; 4];
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        let machine = session.machine();
        assert!(machine.read_hidden_rdram_for_rdp(FB, &mut hidden));
        assert_eq!(hidden, [0, 0b11, 0, 0b11]);
        // Below the framebuffer the boot code's RAM writes cleared them.
        assert!(machine.read_hidden_rdram_for_rdp(FB - 8, &mut hidden));
        assert_eq!(hidden, [0; 4], "below the framebuffer");
    }

    #[test]
    fn the_renderer_receives_ninth_bits_that_cpu_stores_set() {
        // Boot code leaves the ninth bits here clear, and an uncached halfword
        // store with LSB 1 sets both for its halfword (pinch64-core's
        // hidden_rdram_writes.rs). The renderer's own buffer still holds its
        // cleared 0b11 everywhere. The submission must start from the machine's
        // values, or its completion would return 0b11 for the next halfword.
        const OUTSIDE: u32 = 0x0008_0000;
        let mut session = Guest::default()
            .video()
            .tap(|code| {
                code.push(0x3c08_a000 | OUTSIDE >> 16); // lui t0, KSEG1 | OUTSIDE
                code.push(0x3409_0001); // ori t1, zero, 1
                code.push(0xa509_0000); // sh t1, 0(t0)
            })
            .fill_red()
            .idle()
            .boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        let mut hidden = [0; 2];
        assert!(
            session
                .machine()
                .read_hidden_rdram_for_rdp(OUTSIDE, &mut hidden)
        );
        assert_eq!(hidden, [0b11, 0]);
    }

    #[test]
    fn the_scanout_reads_what_the_cpu_wrote() {
        // No RDP work: the renderer sees the framebuffer only through the
        // field-start copy of RDRAM.
        let mut session = Guest::default().cpu_fill_green().video().idle().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        let [r, g, b, _] = session.frame().unwrap().pixel(320, 120);
        assert_eq!([r >> 3, g >> 3, b >> 3], [0, 31, 0]);
    }

    #[test]
    fn each_submission_reads_what_the_cpu_wrote_since_the_last() {
        // The renderer keeps its own copy of RDRAM between submissions and is
        // sent only what changed. Two COPY-mode texture rectangles copy the same
        // texel, which the CPU changes between the submissions. Command fields
        // follow N64brew "Reality Display Processor/Commands" rev. 5947, as in
        // pinch64-rdp's texture.rs.
        const TEX: u32 = 0x0020_0000;
        const LIST_2: u32 = RDP_LIST + 0x60;
        let copy_texel_to_line = |line: u32| {
            vec![
                0x3d10_0001, // SET_TEXTURE_IMAGE RGBA 16-bit, width 2
                TEX,
                0x3510_0200, // SET_TILE RGBA 16-bit, line 1, TMEM 0, tile 0
                0,
                0x3400_0000, // LOAD_TILE tile 0, (0, 0) to (1, 0)
                0x0000_4000,
                0x2600_0000, // SYNC_LOAD
                0,
                0x2400_0000 | (line * 4 + 4), // TEXTURE_RECTANGLE to (0, line + 1)
                line * 4,                     // tile 0 from (0, line)
                0,                            // s = t = 0
                0x1000_0400,                  // dsdx 4.0 (COPY), dtdy 1.0
                0x2900_0000,                  // SYNC_FULL
                0,
            ]
        };
        let mut first = vec![
            0x3f10_027f, // SET_COLOR_IMAGE RGBA 16-bit, width 640
            FB,
            0x2d00_0000, // SET_SCISSOR (0, 0) to (639.0, 240.0)
            0x009f_c3c0,
            0x2f20_0000, // SET_OTHER_MODES, COPY cycle
            0,
        ];
        first.extend(copy_texel_to_line(0));
        let second = copy_texel_to_line(10);
        let submit = |code: &mut Vec<u32>, list: u32, words: usize| {
            code.push(0x3c08_a410); // lui t0, DPC
            code.extend(store(0x00, list));
            code.extend(store(0x04, list + 4 * words as u32));
        };
        let mut guest = Guest::default().video();
        guest.code.push(0x3c08_a020); // lui t0, uncached TEX
        guest.code.extend(store(0, 0xf801_f801));
        submit(&mut guest.code, RDP_LIST, first.len());
        // A distant page changes too, so one sync sends hidden values from
        // two separate ranges (checked in debug builds).
        // Boot cleared it, so odd LSBs set its ninth bits.
        guest.code.push(0x3c08_a030); // lui t0, uncached $30_0000
        guest.code.extend(store(0, 0x0001_0001));
        guest.code.push(0x3c08_a020);
        // Alpha 0 also clears the texel's ninth bits in the machine, which
        // the renderer must then receive too (checked in debug builds).
        guest.code.extend(store(0, 0x07c0_07c0));
        submit(&mut guest.code, LIST_2, second.len());
        guest.data.push((RDP_LIST, first));
        guest.data.push((LIST_2, second));
        let mut session = guest.idle().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        let pixel = |line: u32| {
            session
                .machine()
                .observe_bytes(PhysicalAddress(FB + 2 * 640 * line), 2)
                .map(<[u8]>::to_vec)
        };
        assert_eq!(pixel(0), Some(vec![0xf8, 0x01]), "the first texel");
        assert_eq!(pixel(10), Some(vec![0x07, 0xc0]), "the CPU's new texel");
        let mut hidden = [9; 2];
        assert!(
            session
                .machine()
                .read_hidden_rdram_for_rdp(TEX, &mut hidden)
        );
        assert_eq!(hidden, [0, 0]);
        // The machine records the renderer's TMEM and the register state, so
        // a renderer created after a restore can start from them.
        let state = session.machine().rdp_state().unwrap();
        assert_eq!(state.tmem[..4], [0x07, 0xc0, 0x07, 0xc0], "the second load");
        assert_eq!(
            state.commands,
            [
                [0x2d00_0000, 0x009f_c3c0],
                [0x2f20_0000, 0],
                [0x3d10_0001, TEX],
                [0x3f10_027f, FB],
                [0x3510_0200, 0],
                [0x3200_0000, 0x0000_4000],
            ]
        );
    }

    #[test]
    fn offset_texture_load_reads_the_preceding_framebuffer_fill() {
        // Command fields and the 16-bit fill pattern follow N64brew RDP
        // Commands rev. 5947, as in pinch64-rdp's fill and texture fixtures.
        // The texture image starts four texels before FB. Load Tile's s=4..7
        // reads FB..FB+8 into the first TMEM word. Both submissions run in
        // one field, with no SyncFull between them to publish the fill.
        let fill = [
            0x3f10_027f, // SET_COLOR_IMAGE RGBA16, width 640
            FB,
            0x2d00_0000, // SET_SCISSOR (0, 0) to (639.0, 240.0)
            0x009f_c3c0,
            0x2f30_0000, // SET_OTHER_MODES, FILL cycle
            0,
            0x3700_0000, // SET_FILL_COLOR, even red and odd green
            0xf801_07c0,
            0x3600_c000, // FILL_RECTANGLE (0, 0) to (3, 0)
            0,
        ];
        let load = [
            0x2700_0000, // SYNC_PIPE
            0,
            0x3d10_027f, // SET_TEXTURE_IMAGE RGBA16, width 640
            FB - 8,
            0x3510_0200, // SET_TILE RGBA16, line 1, TMEM word 0, tile 0
            0,
            0x3401_0000, // LOAD_TILE tile 0, (4, 0) to (7, 0)
            0x0001_c000,
        ];

        let mut guest = Guest::default().video();
        guest.code.push(0x3c08_a010); // lui t0, uncached FB
        for offset in [0xfff8, 0xfffc, 0, 4, 8, 12] {
            guest.code.extend(store(offset, 0x5a5a_5a5a));
        }
        guest.code.push(0x3c08_a410); // lui t0, DPC
        let second_list = RDP_LIST + 4 * fill.len() as u32;
        for (address, words) in [(RDP_LIST, fill.as_slice()), (second_list, load.as_slice())] {
            guest.code.extend(store(0, address)); // DPC_START
            guest
                .code
                .extend(store(4, address + 4 * words.len() as u32)); // DPC_END
            guest.data.push((address, words.to_vec()));
        }

        let guest = guest.idle();
        let mut session = guest.boot();
        let renderer = Renderer::new().unwrap();
        eprintln!("paraLLEl-RDP device: {}", renderer.rdp().device());
        assert!(session.attach_renderer(renderer));
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        let pixels = [0xf8, 0x01, 0x07, 0xc0, 0xf8, 0x01, 0x07, 0xc0];
        let mut guarded_color = [0x5a; 24];
        guarded_color[8..16].copy_from_slice(&pixels);
        let machine = session.machine();
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(FB - 8), guarded_color.len()),
            Some(guarded_color.as_slice()),
            "fill and the surrounding guard pixels"
        );
        assert_eq!(
            machine.rdp_state().unwrap().tmem[..8],
            pixels,
            "the texture load sees the fill at its source coordinates"
        );
    }

    #[test]
    fn cpu_texels_just_past_a_clipped_fill_survive_the_next_draw() {
        // Each image uses a single 64-byte row. The rectangles extend
        // into row 1, but the scissor ends at 1.0. Put CPU texels just
        // beyond the first image and use the same page for a second fill.
        let fill = |address, color| {
            vec![
                0x3f10_001f,
                address, // RGBA16, width 32
                0x2d00_0000,
                0x0008_0004, // Scissor to (32, 1)
                0x2f30_0000,
                0, // Fill cycle
                0x3700_0000,
                color,
                0x3607_c004,
                0, // Fill (0, 0) through (31, 1)
            ]
        };
        let load = vec![
            0x2700_0000,
            0, // SyncPipe
            0x3d10_0003,
            FB + 64, // RGBA16, width 4
            0x3510_0200,
            0, // One word per line
            0x3400_0000,
            0x0000_c000, // Load Tile, texels 0 through 3
        ];
        let mut guest = Guest::default().video();
        for (offset, list) in [
            (0, fill(FB, 0xf801_f801)),
            (0x40, fill(FB + 128, 0x07c0_07c0)),
            (0x80, load),
        ] {
            let address = RDP_LIST + offset;
            guest.code.push(0x3c08_a410); // lui t0, DPC
            guest.code.extend(store(0, address));
            guest.code.extend(store(4, address + 4 * list.len() as u32));
            guest.data.push((address, list));
            if offset == 0 {
                guest.code.push(0x3c08_a010); // lui t0, uncached FB
                guest.code.extend(store(64, 0x003f_07c0));
                guest.code.extend(store(68, 0xf801_ffff));
            }
        }

        let mut session = guest.idle().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        session.enable_rdp_draws();
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        let machine = session.machine();
        let pixels = [0x00, 0x3f, 0x07, 0xc0, 0xf8, 0x01, 0xff, 0xff];
        for (offset, color) in [(0, [0xf8, 1]), (128, [7, 0xc0])] {
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(FB + offset), 64),
                Some(color.repeat(32).as_slice())
            );
        }
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(FB + 64), 8),
            Some(pixels.as_slice())
        );
        assert_eq!(machine.rdp_state().unwrap().tmem[..8], pixels);
        let mut hidden = [9; 4];
        assert!(machine.read_hidden_rdram_for_rdp(FB + 64, &mut hidden));
        assert_eq!(hidden, [3, 0, 3, 3]);
        // The two draws and the same-page texture load can share a
        // publication. The CPU's texels lie outside both draws.
        let immediate = std::env::var_os("PINCH64_RDP_DEFER").is_some_and(|v| v == "0");
        assert_eq!(
            session.take_rdp_draws().unwrap().publications,
            if immediate { 3 } else { 1 }
        );
    }

    #[test]
    fn cpu_data_above_a_scissor_or_behind_a_texture_needs_no_publication() {
        // Super Smash Bros. counts in the rows of its depth image above the
        // scissor. Ocarina of Time writes right behind a texture. Do both
        // between two submissions, before the first one's effects arrive.
        const STRIDE: u32 = 32 * 2;
        const TEX: u32 = 0x0002_0040;
        const BEHIND: u32 = TEX + 64;
        let fill = |address, color| {
            vec![
                0x3f10_001f,
                address, // RGBA16, width 32
                0x2d00_0008,
                0x0008_0010, // Scissor (0, 2) to (32, 4)
                0x2f30_0000,
                0, // Fill cycle
                0x3700_0000,
                color,
                0x3607_c00c,
                0, // Fill (0, 0) through (31, 3)
            ]
        };
        let mut first = fill(FB, 0xf801_f801);
        first.extend([
            0x2700_0000,
            0, // SyncPipe
            0x3d10_001f,
            TEX, // RGBA16, width 32
            0x3510_1000,
            0, // Eight words per line
            0x3300_0000,
            0x0001_f000, // Load Block, texels 0 through 31
        ]);
        let mut guest = Guest::default().video();
        guest.code.push(0x3c08_a010); // lui t0, uncached FB
        guest.code.extend(store(4, 41));
        guest.code.push(0x3c08_a002); // lui t0, uncached 0x2_0000
        for offset in (0..64).step_by(4) {
            let address = (TEX & 0xffff) + offset;
            guest.code.extend(store(address, 0x5a5a_a5a5));
        }
        for (offset, list) in [(0, first), (0x80, fill(FB + 0x1000, 0x07c0_07c0))] {
            let address = RDP_LIST + offset;
            guest.code.push(0x3c08_a410); // lui t0, DPC
            guest.code.extend(store(0, address));
            guest.code.extend(store(4, address + 4 * list.len() as u32));
            guest.data.push((address, list));
            if offset == 0 {
                guest.code.extend([
                    0x3c08_a010, // lui t0, uncached FB
                    0x8d09_0004, // lw t1, 4(t0)
                    0x2529_0001, // addiu t1, t1, 1
                    0xad09_0004, // sw t1, 4(t0)
                    0x3c08_a002, // lui t0, uncached 0x2_0000
                ]);
                guest.code.extend(store(BEHIND & 0xffff, 0x1234_5678));
            }
        }

        let mut session = guest.idle().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        session.enable_rdp_draws();
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        let machine = session.machine();
        let read = |at, bytes| machine.observe_bytes(PhysicalAddress(at), bytes).unwrap();
        assert_eq!(read(FB, 12), [0, 0, 0, 0, 0, 0, 0, 42, 0, 0, 0, 0]);
        for (image, color) in [(FB, [0xf8, 1]), (FB + 0x1000, [7, 0xc0])] {
            let drawn = 2 * STRIDE as usize;
            assert_eq!(read(image + 2 * STRIDE, drawn), color.repeat(drawn / 2));
            assert_eq!(read(image + 4 * STRIDE, 4), [0; 4]);
        }
        assert_eq!(read(BEHIND, 4), [0x12, 0x34, 0x56, 0x78]);
        let tmem = &machine.rdp_state().unwrap().tmem;
        assert_eq!(tmem[..64], [0x5a, 0x5a, 0xa5, 0xa5].repeat(16));
        let immediate = std::env::var_os("PINCH64_RDP_DEFER").is_some_and(|v| v == "0");
        assert_eq!(
            session.take_rdp_draws().unwrap().publications,
            if immediate { 2 } else { 1 }
        );
    }

    #[test]
    fn a_cpu_write_under_disabled_depth_reaches_the_next_texture_load() {
        // The fill binds no Z image. At its power-on address (zero), a
        // 640x240 depth plane would span both command lists and the texels.
        // The CPU replaces the texels *after* DPC_END and before Load Tile.
        const TEX: u32 = 0x0002_0000;
        const SECOND: u32 = RDP_LIST + 0x40;
        let load = vec![
            0x2700_0000,
            0, // SyncPipe
            0x3d10_0003,
            TEX, // Set Texture Image, RGBA16, width 4
            0x3510_0200,
            0, // Set Tile, one word per line, TMEM offset 0
            0x3400_0000,
            0x0000_c000, // Load Tile, texels 0 through 3
        ];
        let mut guest = Guest::default().video().fill_red();
        guest.code.push(0x3c08_a002); // lui t0, uncached TEX
        guest.code.extend(store(0, 0x003f_07c0));
        guest.code.extend(store(4, 0xf801_ffff));
        guest.code.push(0x3c08_a410); // lui t0, DPC
        guest.code.extend(store(0, SECOND));
        guest.code.extend(store(4, SECOND + 4 * load.len() as u32));
        guest.data.push((SECOND, load));

        let mut session = guest.idle().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        session.enable_rdp_draws();
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        let machine = session.machine();
        let pixels = [0x00, 0x3f, 0x07, 0xc0, 0xf8, 0x01, 0xff, 0xff];
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(FB), 2),
            Some([0xf8, 1].as_slice())
        );
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(TEX), 8),
            Some(pixels.as_slice())
        );
        assert_eq!(machine.rdp_state().unwrap().tmem[..8], pixels);
        let mut hidden = [9; 4];
        assert!(machine.read_hidden_rdram_for_rdp(TEX, &mut hidden));
        assert_eq!(hidden, [3, 0, 3, 3]);
        let immediate = std::env::var_os("PINCH64_RDP_DEFER").is_some_and(|v| v == "0");
        assert_eq!(
            session.take_rdp_draws().unwrap().publications,
            if immediate { 2 } else { 1 }
        );
    }

    #[test]
    fn rsp_dpc_end_cutoff_preserves_copy_draws_and_sync_full() {
        const STRIDE: u32 = 640 * 2;
        const LOWER_ROW: u32 = 10;
        const TEX: u32 = 0x0020_0000;
        const SYNC_MARKER: u32 = 0xaf0;
        const GUARDS: [u32; 4] = [
            12,
            LOWER_ROW * STRIDE + 12,
            STRIDE,
            (LOWER_ROW + 1) * STRIDE,
        ];

        let mut list = vec![
            0x3f10_027f, // SET_COLOR_IMAGE RGBA16, width 640.
            FB,
            0x2d00_0000, // SET_SCISSOR (0, 0) to (639, 16).
            0x009f_c040,
            0x2f20_0000, // SET_OTHER_MODES, COPY cycle.
            0,
        ];
        let after_state = list.len();
        let copy_row = |row, texture| {
            [
                0x2700_0000, // SYNC_PIPE before changing texture state.
                0,
                0x3d10_0003, // SET_TEXTURE_IMAGE RGBA16, width 4.
                texture,
                0x3510_0200, // SET_TILE tile 0, one TMEM word per line.
                0,
                0x3400_0000, // LOAD_TILE tile 0, (0, 0) through (3, 0).
                0x0000_c000,
                0x2600_0000, // SYNC_LOAD.
                0,
                0x2400_0000 | (row * 4), // COPY includes both bounds, one texel.
                row * 4,
                0,           // s = t = 0.
                0x1000_0400, // dsdx = 4, dtdy = 1.
            ]
        };
        list.extend(copy_row(0, TEX));
        let after_first_draw = list.len();
        list.extend(copy_row(LOWER_ROW, TEX + 16));
        list.extend([0x2900_0000, 0]); // The only SYNC_FULL.
        let final_end = RDP_LIST + 4 * list.len() as u32;

        // Both RSP programs submit the same words. One first END stops at the
        // state prefix. The other also includes the first texture copy. The
        // CPU leaves the sources and destinations alone until SYNC_FULL.
        for (label, early_words) in [("packed", after_state), ("split", after_first_draw)] {
            let first_end = RDP_LIST + 4 * early_words as u32;
            let rsp = [
                0x3401_0000 | RDP_LIST,  // ori at, zero, RDP_LIST.
                0x4081_4000,             // mtc0 at, DPC_START.
                0x3401_0000 | first_end, // ori at, zero, first_end.
                0x4081_4800,             // mtc0 at, DPC_END.
                0x3401_0000 | final_end, // ori at, zero, final_end.
                0x4081_4800,             // mtc0 at, DPC_END.
                0x0000_000d,             // break.
            ];
            let mut guest = Guest::default().video();
            guest.code.push(0x3c08_a020); // Uncached textures.
            for offset in [0, 4] {
                guest.code.extend(store(offset, 0xf801_f801)); // Red RGBA5551.
                guest.code.extend(store(offset + 16, 0x003f_003f)); // Blue RGBA5551.
            }
            guest.code.push(0x3c08_a010); // Uncached framebuffer.
            for offset in GUARDS {
                guest.code.extend(store(offset, 0x5a5a_5a5a));
            }
            guest.code.push(0x3c08_a400); // SP IMEM at offset 0x1000.
            for (index, word) in rsp.into_iter().enumerate() {
                guest.code.extend(store(0x1000 + 4 * index as u32, word));
            }
            guest.code.push(0x3c08_a430); // MI.
            guest.code.extend(store(0, 0x0800)); // Clear any previous DP interrupt.
            guest.code.extend([
                0x3c08_a408, // SP PC = 0.
                0xad00_0000,
                0x3c08_a404,
                0x3409_0005, // CLR_HALT | CLR_BROKE.
                0xad09_0010,
                0x3c08_a430, // MI.
                0x8d09_0008, // Poll MI_INTR for DP interrupt.
                0x3129_0020,
                0x1120_fffd,
                0,
                0x3c08_a000, // Uncached guest marker.
            ]);
            guest.code.extend(store(SYNC_MARKER, 1));
            guest.data.push((RDP_LIST, list.clone()));

            let mut session = guest.idle().boot();
            let renderer = Renderer::new().unwrap();
            eprintln!("paraLLEl-RDP device: {}", renderer.rdp().device());
            assert!(session.attach_renderer(renderer));
            assert_eq!(
                session.run_field(ControllerState::default()),
                CartridgeField::Field,
                "{label}"
            );
            let machine = session.machine();
            let read = |at, len| machine.observe_bytes(PhysicalAddress(at), len);
            assert_eq!(
                read(SYNC_MARKER, 4),
                Some([0, 0, 0, 1].as_slice()),
                "{label}"
            );
            assert_eq!(read(FB, 2), Some([0xf8, 0x01].as_slice()), "{label}");
            assert_eq!(
                read(FB + LOWER_ROW * STRIDE, 2),
                Some([0, 0x3f].as_slice()),
                "{label}"
            );
            for offset in GUARDS {
                assert_eq!(read(FB + offset, 4), Some([0x5a; 4].as_slice()), "{label}");
            }
        }
    }

    /// RSP loop that waits until the SP DMA mirror in COP0 $c6 reads clear.
    const WAIT_FOR_SP_DMA: [u32; 3] = [
        0x4006_3000, // MFC0 $6, SP_DMA_BUSY.
        0x14c0_fffe, // BNE $6, $0, back to the MFC0.
        0,
    ];

    #[test]
    fn rsp_draws_preserve_framebuffer_and_dma_feedback() {
        const STRIDE: u32 = 32 * 2;
        const DMA_ROW: u32 = 68 * STRIDE;
        const DMA_PIXELS: u32 = 0x003e_f801; // Blue (LSB 0) and red (LSB 1).
        const BLEND_LIST: u32 = RDP_LIST + 0x40;
        const LOAD_LIST: u32 = RDP_LIST + 0x80;
        let fill = [
            0x3f10_001f,
            FB, // RGBA16 color image, width 32.
            0x3e00_0000,
            FB + 144 * STRIDE, // Depth starts at the second draw's exclusive scissor bound.
            0x2d00_0000,
            0x0007_c030, // Scissor (0, 0) to (31, 12).
            0x2f30_0000,
            0, // FILL cycle.
            0x3700_0000,
            0xf801_f801, // Red.
            0x3600_c01c,
            0, // Fill (0, 0) through (3, 7).
        ];
        let blend = [
            0x2700_0000,
            0, // SyncPipe.
            0x2d00_0000,
            0x0007_c240, // Extend the scissor to row 144.
            0x2f00_00f0,
            0xf550_4040, // 1-cycle, no dither, force blend fog with memory color.
            0x3cff_ffff,
            0xfffd_f6fb, // Combiner returns primitive color and alpha.
            0x3a00_0000,
            0x0000_00ff,
            0x3800_0000,
            0x00f8_0080, // Green fog at half alpha, B = 1 - A.
            0x3601_c120,
            0x0000_0004, // Rectangle from (0, 1) to (7, 72).
        ];
        for (dma, expected_dma_row) in [
            (FB + 0x6000, [0x03c0, 0x03c0]),      // Outside both draw footprints.
            (FB + DMA_ROW + 8, [0x03de, 0x7bc0]), // Read by the blend only.
        ] {
            let load = [
                0x2700_0000,
                0, // SyncPipe.
                0x3d10_0003,
                dma + 8, // RGBA16, width 4. Source is the second DMA beat.
                0x3510_0200,
                0, // RGBA16 tile 0 at TMEM 0, one word per line.
                0x3400_0000,
                0x0000_c000, // Load tile 0, (0, 0) through (3, 0).
            ];
            let mut rsp = vec![
                0x2403_0020, // Give the CPU time to warm its cached loop.
                0x2463_ffff,
                0x1460_fffe,
                0,
            ];
            let move_to_cop0 = |rsp: &mut Vec<u32>, register: u32, value: u32| {
                rsp.extend([
                    0x3c01_0000 | value >> 16,
                    0x3421_0000 | value & 0xffff,
                    0x4081_0000 | register << 11,
                ]);
            };
            let submit = |rsp: &mut Vec<u32>, address, words: usize| {
                move_to_cop0(rsp, 8, address); // DPC_START.
                move_to_cop0(rsp, 9, address + 4 * words as u32); // DPC_END.
            };
            submit(&mut rsp, RDP_LIST, fill.len());
            rsp.extend([
                0x3c05_0000 | DMA_PIXELS >> 16,
                0x34a5_0000 | DMA_PIXELS & 0xffff,
            ]);
            for offset in [0x20, 0x24, 0x28, 0x2c] {
                rsp.push(0xac05_0000 | offset); // Put two RDRAM beats in SP DMEM.
            }
            move_to_cop0(&mut rsp, 0, 0x20); // SP_MEM_ADDR.
            move_to_cop0(&mut rsp, 1, dma); // SP_DRAM_ADDR.
            move_to_cop0(&mut rsp, 3, 15); // SP_WR_LEN, two eight-byte beats.
            rsp.extend(WAIT_FOR_SP_DMA);
            submit(&mut rsp, BLEND_LIST, blend.len());
            submit(&mut rsp, LOAD_LIST, load.len());
            rsp.push(0x0000_000d); // BREAK.

            let mut guest = Guest::default().video();
            guest.code.push(0x3c08_a010); // Uncached framebuffer.
            for offset in [4 * STRIDE + 4, 4 * STRIDE + 12, DMA_ROW + 8] {
                guest.code.extend(store(offset, 0x0001_0001)); // Black inputs.
            }
            guest.code.extend(store(4 * STRIDE + 20, 0x003f_003f)); // Blue guard.
            guest.code.push(0x3c08_a400); // SP IMEM at offset 0x1000.
            for (index, word) in rsp.into_iter().enumerate() {
                guest.code.extend(store(0x1000 + 4 * index as u32, word));
            }
            guest.code.extend([
                0x3c08_a408, // Set SP_PC to 0.
                0xad00_0000,
                0x3c08_a404,
                0x3409_0005, // CLR_HALT | CLR_BROKE.
                0xad09_0010,
                0x240a_0080, // The CPU runs a register loop while SP runs.
                0x254a_ffff,
                0x1540_fffe,
                0,
            ]);
            guest.data.push((RDP_LIST, fill.to_vec()));
            guest.data.push((BLEND_LIST, blend.to_vec()));
            guest.data.push((LOAD_LIST, load.to_vec()));

            let mut session = guest.idle().boot();
            let renderer = Renderer::new().unwrap();
            eprintln!("paraLLEl-RDP device: {}", renderer.rdp().device());
            assert!(session.attach_renderer(renderer));
            session.enable_rdp_draws();
            assert_eq!(
                session.run_field(ControllerState::default()),
                CartridgeField::Field
            );
            // Deferred, the fill stays unpublished across the SP DMA, which
            // is outside every pending footprint in both arms. All three
            // submissions share a publication, also when the load reads a
            // page the blend writes (the load source follows the DMA).
            // Immediate, a load never joins a draw window, and a DMA into the
            // blend's page keeps the blend out of the fill's window.
            let immediate = std::env::var_os("PINCH64_RDP_DEFER").is_some_and(|v| v == "0");
            let separate = dma != FB + 0x6000;
            assert_eq!(
                session.take_rdp_draws().unwrap().publications,
                1 + u64::from(immediate) * (1 + u64::from(separate)),
                "publications with the DMA at {dma:#x}"
            );
            let machine = session.machine();
            let pixel = |row: u32, x: u32| {
                let bytes = machine
                    .observe_bytes(PhysicalAddress(FB + row * STRIDE + 2 * x), 2)
                    .unwrap();
                u16::from_be_bytes(bytes.try_into().unwrap()) & !1
            };
            // Both the manual blend formula and the 5-bit weights produce 15
            // for a half-weight full channel (see pinch64-rdp's blend_depth.rs).
            assert_eq!(pixel(4, 2), 0x7bc0, "red fill under green fog");
            assert_eq!(pixel(4, 6), 0x03c0, "black beside the fill under green fog");
            assert_eq!(pixel(4, 10), 0x003e, "blue guard outside both rectangles");
            assert_eq!(
                [pixel(68, 4), pixel(68, 5)],
                expected_dma_row,
                "memory color at the second draw's DMA-sensitive pixels"
            );
            let untouched_dma = [0x00, 0x3e, 0xf8, 0x01, 0x00, 0x3e, 0xf8, 0x01];
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(dma + 8), 8),
                Some(untouched_dma.as_slice())
            );
            let mut hidden = [9; 4];
            assert!(machine.read_hidden_rdram_for_rdp(dma + 8, &mut hidden));
            assert_eq!(hidden, [0, 3, 0, 3], "DMA halfword LSBs");
            assert_eq!(machine.rdp_state().unwrap().tmem[..8], untouched_dma);
        }
    }

    #[test]
    fn a_texture_load_and_following_draw_observe_ordered_depth_versions() {
        const TEX: u32 = 0x0020_0000;
        const STRIDE: u32 = 32 * 2;
        const BLEND_LIST: u32 = RDP_LIST + 0x40;
        const DMA_DEPTH: u32 = 4 * STRIDE + 8;
        const RED: u32 = 0xf801_f801;
        const BLUE: u32 = 0x003f_003f;
        const FAR_Z: u32 = 0xfffc_fffc;
        let load = [
            0x3f10_001f,
            FB, // RGBA16 color image, width 32.
            0x3e00_0000,
            0x0080_0000, // Addresses the depth plane at 0 in the pinned renderer.
            0x2d00_0000,
            0x0007_c030, // Scissor (0, 0) to (31, 12).
            0x3d10_0003,
            TEX, // RGBA16 texture image, width 4.
            0x3510_0200,
            0, // RGBA16 tile 0 at TMEM 0, one word per line.
            0x3400_0000,
            0x0000_c000, // Load tile 0, (0, 0) through (3, 0).
        ];
        let blend = [
            0x2700_0000,
            0, // SyncPipe.
            0x2f00_0cf0,
            0x0550_4054, // 1-cycle RGB, blend with memory and compare primitive Z.
            0x3cff_ffff,
            0xfffc_f279, // Combiner returns TEXEL0 color and alpha.
            0x3800_0000,
            0x0000_0080, // Fog alpha supplies the half weight.
            0x2e00_0000,
            0x2000_0001, // Primitive Z between the near DMA and far initial values.
            0x2401_c020,
            0x0000_0004, // Texture rectangle from (0, 1) to (7, 8).
            0,
            0, // All pixels sample the first texel at s = t = 0.
        ];
        for (dma, dma_value, color) in [(TEX, BLUE, 0x7800), (DMA_DEPTH, 0, 0)] {
            let mut rsp = vec![
                0x2403_0020, // Let the CPU warm its cached loop.
                0x2463_ffff,
                0x1460_fffe,
                0,
            ];
            let move_to_cop0 = |rsp: &mut Vec<u32>, register: u32, value: u32| {
                rsp.extend([
                    0x3c01_0000 | value >> 16,
                    0x3421_0000 | value & 0xffff,
                    0x4081_0000 | register << 11,
                ]);
            };
            let submit = |rsp: &mut Vec<u32>, address, words: usize| {
                move_to_cop0(rsp, 8, address); // DPC_START.
                move_to_cop0(rsp, 9, address + 4 * words as u32); // DPC_END.
            };
            submit(&mut rsp, RDP_LIST, load.len());
            rsp.extend([
                0x3c05_0000 | dma_value >> 16,
                0x34a5_0000 | dma_value & 0xffff,
                0xac05_0020,
                0xac05_0024,
            ]);
            move_to_cop0(&mut rsp, 0, 0x20); // SP_MEM_ADDR.
            move_to_cop0(&mut rsp, 1, dma); // SP_DRAM_ADDR.
            move_to_cop0(&mut rsp, 3, 7); // SP_WR_LEN, one eight-byte beat.
            rsp.extend(WAIT_FOR_SP_DMA);
            submit(&mut rsp, BLEND_LIST, blend.len());
            rsp.push(0x0000_000d); // BREAK.

            let mut guest = Guest::default().video();
            guest.code.push(0x3c08_a020); // Uncached texture source.
            guest.code.extend(store(0, RED));
            guest.code.extend(store(4, RED));
            for (base, value) in [(0x3c08_a010, 0x0001_0001), (0x3c08_a000, FAR_Z)] {
                guest.code.push(base);
                for offset in [4, 8, 12] {
                    guest.code.extend(store(4 * STRIDE + offset, value));
                }
            }
            guest.code.push(0x3c08_a010); // Uncached framebuffer.
            guest.code.extend(store(4 * STRIDE + 20, 0x07c1_07c1)); // Green guard.
            guest.code.push(0x3c08_a400); // SP IMEM at offset 0x1000.
            for (index, word) in rsp.into_iter().enumerate() {
                guest.code.extend(store(0x1000 + 4 * index as u32, word));
            }
            guest.code.extend([
                0x3c08_a408, // Set SP_PC to 0.
                0xad00_0000,
                0x3c08_a404,
                0x3409_0005, // CLR_HALT | CLR_BROKE.
                0xad09_0010,
                0x240a_0080,
                0x254a_ffff,
                0x1540_fffe,
                0,
            ]);
            guest.data.push((RDP_LIST, load.to_vec()));
            guest.data.push((BLEND_LIST, blend.to_vec()));
            let mut session = guest.idle().boot();
            let renderer = Renderer::new().unwrap();
            eprintln!("paraLLEl-RDP device: {}", renderer.rdp().device());
            assert!(session.attach_renderer(renderer));
            assert_eq!(
                session.run_field(ControllerState::default()),
                CartridgeField::Field
            );

            let machine = session.machine();
            let pixel = |x: u32| {
                let bytes = machine
                    .observe_bytes(PhysicalAddress(FB + 4 * STRIDE + 2 * x), 2)
                    .unwrap();
                u16::from_be_bytes(bytes.try_into().unwrap()) & !1
            };
            // The red tile was loaded before DMA. A half-weight saturated
            // channel blends to 15 in RGB555. The nearer DMA Z rejects the
            // affected pixel when the draw reads the normalized depth plane.
            assert_eq!(pixel(2), 0x7800, "red texel over black");
            assert_eq!(pixel(4), color, "color at the DMA-sensitive pixel");
            assert_eq!(pixel(10), 0x07c0, "outside the texture rectangle");
            let bytes = dma_value.to_be_bytes().repeat(2);
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(dma), bytes.len()),
                Some(bytes.as_slice())
            );
            let mut hidden = [9; 4];
            assert!(machine.read_hidden_rdram_for_rdp(DMA_DEPTH, &mut hidden));
            assert_eq!(hidden, [0; 4], "depth halfwords preserve their low bits");
            assert_eq!(
                machine.rdp_state().unwrap().tmem[..8],
                [0xf8, 1, 0xf8, 1, 0xf8, 1, 0xf8, 1],
                "TMEM has the pre-DMA texture"
            );
        }
    }

    /// Boot a guest that submits `list` once, then idles.
    fn submit_once(mut guest: Guest, list: Vec<u32>) -> CartridgeSession {
        guest.code.push(0x3c08_a410); // lui t0, DPC
        guest.code.extend(store(0x00, RDP_LIST));
        guest
            .code
            .extend(store(0x04, RDP_LIST + 4 * list.len() as u32));
        guest.data.push((RDP_LIST, list));
        let mut session = guest.idle().boot();
        let renderer = Renderer::new().unwrap();
        eprintln!("paraLLEl-RDP device: {}", renderer.rdp().device());
        assert!(session.attach_renderer(renderer));
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        session
    }

    #[test]
    fn a_triangle_publishes_both_partial_scanlines() {
        const WIDTH: u32 = 640;
        const FIRST: u32 = 2 * (10 * WIDTH + 16);
        const ABOVE: u32 = FIRST - 2 * WIDTH;
        const LAST: u32 = 2 * (26 * WIDTH + 16);
        const BELOW: u32 = LAST + 2 * WIDTH;
        let list = vec![
            0x3f10_027f, // SET_COLOR_IMAGE RGBA16, width 640
            FB,
            0x2d00_0029, // SET_SCISSOR (0, 10.25) to (32, 32)
            0x0008_0080,
            0x2f00_00f0, // SET_OTHER_MODES, one cycle, no dither
            0x0000_0208, // AA_EN and CVG_DST_ZAP
            0x3cff_ffff, // SET_COMBINE, primitive color and alpha
            0xfffd_f6fb,
            0x3a00_0000, // SET_PRIM_COLOR, red
            0xff00_00ff,
            // FILL_TRIANGLE edges as in pinch64-rdp/tests/triangle.rs's flat
            // bottom case, with vertices (16, -0.75), (4, 26.75), (28, 26.75).
            // The major and upper minor slopes are +12/27.5 and -12/27.5.
            0x0800_006b, // right major, YL = 26.75
            0x006b_3ffd, // YM = 26.75, YH = -0.75
            0x0004_0000, // XL = 4
            0,
            0x0010_0000, // XH = 16
            0x0000_6fb5,
            0x0010_0000, // XM = 16
            0xffff_904b,
            0x2900_0000, // SYNC_FULL
            0,
        ];
        let mut guest = Guest::default().video();
        guest.code.push(0x3c08_a010); // t0 = uncached FB
        guest.code.extend(store(ABOVE, 0x1234_1234));
        guest.code.extend(store(FIRST, 0x1234_1234));
        guest.code.push(0x3508_8000); // t0 = uncached FB + 0x8000
        guest.code.extend(store(LAST - 0x8000, 0x1234_1234));
        guest.code.extend(store(BELOW - 0x8000, 0x1234_1234));
        guest.code.push(0x3c08_a410); // lui t0, DPC
        guest.code.extend(store(0x00, RDP_LIST));
        guest
            .code
            .extend(store(0x04, RDP_LIST + 4 * list.len() as u32));
        guest.data.push((RDP_LIST, list));

        let mut session = guest.idle().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        let machine = session.machine();
        // At x = 16 both partial scanlines cover three quarter rows across
        // the full pixel. The covered samples write red. CVG_DST_ZAP stores
        // the high coverage bit with the color and the other two in hidden RAM.
        for (offset, color, coverage) in [
            (ABOVE, [0x12, 0x34], 0),
            (FIRST, [0xf8, 0x01], 3),
            (LAST, [0xf8, 0x01], 3),
            (BELOW, [0x12, 0x34], 0),
        ] {
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(FB + offset), 2),
                Some(color.as_slice())
            );
            let mut hidden = [9];
            assert!(machine.read_hidden_rdram_for_rdp(FB + offset, &mut hidden));
            assert_eq!(hidden, [coverage]);
        }
    }

    #[test]
    fn a_fill_rectangle_publishes_its_first_and_last_rows() {
        let list = vec![
            0x3f10_027f, // SET_COLOR_IMAGE RGBA16, width 640
            FB,
            0x2d03_0020, // SET_SCISSOR (12, 8) to (31, 20)
            0x0007_c050,
            0x2f30_0000, // SET_OTHER_MODES, FILL cycle
            0,
            0x3700_0000, // SET_FILL_COLOR
            0xf801_f800,
            0x3605_c03c, // FILL_RECTANGLE (8, 10.75) to (23, 15)
            0x0002_002b,
            0x2900_0000, // SYNC_FULL
            0,
        ];
        let offset = |x: u32, y: u32| 2 * (y * 640 + x);
        // FILL rounds the top down and includes the lower edge (N64brew
        // "Reality Display Processor/Commands" rev. 5947). Scissor clips x < 12.
        let probes = [
            (12, 9, false),
            (10, 10, false),
            (12, 10, true),
            (12, 12, true),
            (12, 15, true),
            (24, 15, false),
            (12, 16, false),
        ];
        let mut guest = Guest::default().video();
        guest.code.push(0x3c08_a010); // t0 = uncached FB
        for (x, y, _) in probes {
            guest.code.extend(store(offset(x, y), 0x1234_1235));
        }
        let session = submit_once(guest, list);
        let machine = session.machine();
        for (x, y, filled) in probes {
            // Both the CPU word store and the FILL store copy each color LSB
            // to both hidden bits. The fill reverses the sentinel's pattern.
            let (color, coverage) = if filled {
                ([0xf8, 0x01, 0xf8, 0x00], [3, 0])
            } else {
                ([0x12, 0x34, 0x12, 0x35], [0, 3])
            };
            let address = FB + offset(x, y);
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(address), 4),
                Some(color.as_slice()),
                "color at ({x}, {y})"
            );
            let mut hidden = [9; 2];
            assert!(machine.read_hidden_rdram_for_rdp(address, &mut hidden));
            assert_eq!(hidden, coverage, "hidden bits at ({x}, {y})");
        }
    }

    #[test]
    fn a_16_bit_image_at_an_odd_address_starts_at_its_pixel() {
        // paraLLEl-RDP indexes a 16-bit color image by halfword
        // (`push.addr_index = fb.addr >> 1` in rdp_renderer.cpp), so the
        // image at FB + 1 is drawn from FB.
        let list = vec![
            0x3f10_027f, // SET_COLOR_IMAGE RGBA 16-bit, width 640, at FB + 1
            FB + 1,
            0x2d00_0000, // SET_SCISSOR (0, 0) to (8.0, 1.0)
            0x0002_0004,
            0x2f30_0000, // SET_OTHER_MODES, FILL cycle
            0,
            0x3700_0000, // SET_FILL_COLOR
            0xf801_f801,
            0x3601_c000, // FILL_RECTANGLE (0, 0) to (7, 0)
            0,
            0x2900_0000, // SYNC_FULL
            0,
        ];
        let session = submit_once(Guest::default().video(), list);
        assert_eq!(
            session.machine().observe_bytes(PhysicalAddress(FB), 6),
            Some([0xf8, 0x01, 0xf8, 0x01, 0xf8, 0x01].as_slice())
        );
    }

    #[test]
    fn the_renderer_rdram_size_follows_the_expansion_pak() {
        let image = Guest::default().video().idle().image();
        let expanded = LaunchHardware {
            expansion_pak: true,
            is_viewer: false,
            ..LaunchHardware::default()
        };
        let mut session =
            CartridgeSession::boot_with_hardware(image.clone(), None, expanded).unwrap();
        assert!(!session.attach_renderer(Renderer::new().unwrap()));
        assert!(session.attach_renderer(Renderer::with_expansion_pak().unwrap()));
        // Four-device discovery can take more than one request.
        let first_field = (0..4)
            .map(|_| session.run_field(ControllerState::default()))
            .find(|field| *field != CartridgeField::NoField);
        assert_eq!(first_field, Some(CartridgeField::Field));
        assert!(session.frame().is_some());
        let mut base = CartridgeSession::boot(image, None).unwrap();
        assert!(!base.attach_renderer(Renderer::with_expansion_pak().unwrap()));
    }

    #[test]
    fn a_state_restores_only_with_the_same_renderer_choice() {
        let guest = Guest::default().video().fill_red().idle();
        let plain = guest.boot().snapshot().unwrap();
        let mut session = guest.boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        let rendered = session.snapshot().unwrap();
        assert_eq!(session.restore(&plain), Err(RestoreError::OtherRenderer));
        assert_eq!(
            guest.boot().restore(&rendered),
            Err(RestoreError::OtherRenderer)
        );
        assert_eq!(session.restore(&rendered), Ok(()));
    }

    #[test]
    fn restoring_a_renderer_replays_vi_gamma_dither() {
        // All three channels hold the same midrange value, 15 in RGBA5551.
        // Turn on VI gamma dither without the gamma curve (VI control bit 2,
        // N64brew "Video Interface" revision 5791).
        let mut guest = Guest::default().video().fill(0x7bdf_7bdf);
        guest.code.push(0x3c08_a440); // t0 = VI
        guest.code.extend(store(0x00, 0x3306));
        let guest = guest.idle();
        let mut session = guest.boot();
        let renderer = Renderer::new().unwrap();
        eprintln!("paraLLEl-RDP device: {}", renderer.rdp().device());
        assert!(session.attach_renderer(renderer));

        let field = |session: &mut CartridgeSession| {
            assert_eq!(
                session.run_field(ControllerState::default()),
                CartridgeField::Field
            );
        };
        field(&mut session);
        field(&mut session);
        field(&mut session);
        let previous = session.frame().unwrap().clone();
        let snapshot = session.snapshot().unwrap();
        let bytes = snapshot.to_bytes();
        {
            let (header, machine) = session.encoded_snapshot_parts().unwrap();
            assert!(bytes.starts_with(&header));
            assert!(bytes[header.len()..] == machine);
        }
        field(&mut session);

        let expected = session.frame().unwrap().clone();
        let digest = session.machine().state_digest();
        assert_eq!((expected.width, expected.height), (640, 240));
        let mut changed = false;
        // Check the actual color and temporal variation well inside the
        // active image. There is no guest framebuffer write between fields.
        for y in 100..120 {
            for x in 300..320 {
                let before = previous.pixel(x, y);
                let after = expected.pixel(x, y);
                for channel in 0..3 {
                    assert_eq!(before[channel] >> 3, 15);
                    assert_eq!(after[channel] >> 3, 15);
                    changed |= before[channel] != after[channel];
                }
            }
        }
        assert!(changed, "VI gamma dither varies across fields");

        // A write interrupted between the new header and an old, intact
        // machine of the same length must not mix two different VI fields.
        // Even with the same delay-slot state, variable-width machine
        // fields can change size. Look for an actual match to field three
        // over at most two five-field VI leap patterns.
        let old = &bytes;
        let new = (4..=13)
            .map(|number| {
                if number > 4 {
                    field(&mut session);
                }
                session.snapshot().unwrap().to_bytes()
            })
            .find(|new| new.len() == old.len())
            .expect("a later idle checkpoint the same size as field three");
        assert_ne!(&old[36..40], &new[36..40]);
        assert_ne!(old.last_chunk::<4>(), new.last_chunk::<4>());
        CartridgeSnapshot::from_bytes(old, &session).unwrap();
        CartridgeSnapshot::from_bytes(&new, &session).unwrap();
        let mut torn = new[..84].to_vec();
        torn.extend_from_slice(&old[84..]);
        assert_eq!(
            CartridgeSnapshot::from_bytes(&torn, &session).err(),
            Some(RestoreError::State(SnapshotError::InvalidState))
        );

        // The three little-endian continuation words follow the 30-byte
        // tag and two flag bytes. Even a low bit of the VI frame count
        // changes the next dithered picture without changing machine state.
        for offset in [36, 32, 40] {
            let mut damaged = bytes.clone();
            damaged[offset] ^= 1;
            assert_eq!(
                CartridgeSnapshot::from_bytes(&damaged, &session).err(),
                Some(RestoreError::State(SnapshotError::InvalidState)),
                "damaged renderer continuation at {offset}"
            );
        }
        let mut fresh = guest.boot();
        assert!(fresh.attach_renderer(Renderer::new().unwrap()));
        fresh
            .restore(&CartridgeSnapshot::from_bytes(&bytes, &fresh).unwrap())
            .unwrap();
        session.restore(&snapshot).unwrap();
        for session in [&mut session, &mut fresh] {
            field(session);
            assert_eq!(session.machine().state_digest(), digest);
            let actual = session.frame().unwrap();
            assert_eq!(
                (actual.width, actual.height),
                (expected.width, expected.height)
            );
            assert!(
                actual.rgba == expected.rgba,
                "restored VI gamma dither differs"
            );
        }
    }

    #[test]
    fn a_render_halt_cannot_replace_a_valid_snapshot() {
        let mut guest = Guest::default().video().fill_red();
        guest.code.extend([
            0x3c0a_000f, // t2 = 1,000,000: about 2.5 fields of delay
            0x354a_4240,
            0x254a_ffff, // loop: addiu t2, t2, -1
            0x1540_fffe, // bne t2, zero, loop
            0,
            0x3c08_a400, // copy the next code into SP DMEM
        ]);
        for (index, word) in [
            0x3c08_a470, // t0 = RI
            0x2409_0001, // select an RI mode that disables the chip bus
            0xad09_0000,
            0x1000_ffff, // wait for the next VI field without accessing RDRAM
            0,
        ]
        .into_iter()
        .enumerate()
        {
            guest.code.extend(store(0x200 + 4 * index as u32, word));
        }
        guest.code.extend([0x3508_0200, 0x0100_0008, 0]); // jump to DMEM
        let mut session = guest.boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        let checkpoint = session.snapshot().unwrap();

        let mut result = CartridgeField::Field;
        for _ in 0..6 {
            result = session.run_field(ControllerState::default());
            if result != CartridgeField::Field {
                break;
            }
        }
        assert_eq!(
            result,
            CartridgeField::Halted(Halt::Render(pinch64_host::RenderError::UnmappedRdram))
        );
        assert!(!session.machine().rdp_output_pending());
        assert!(session.snapshot().is_none());
        assert!(session.encoded_snapshot_parts().is_none());

        session.restore(&checkpoint).unwrap();
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        assert!(session.snapshot().is_some());
    }

    #[test]
    fn a_fill_to_low_current_rdram_halts_without_changing_guest_bytes() {
        const LOW_CURRENT_FB: u32 = 0x0020_2000;
        const GUARDED_WORDS: [u32; 4] = [0x5a5a_5a5a, 0x1234_5678, 0x1234_5678, 0xa5a5_a5a5];
        // N64brew RDP Commands rev. 5947. The even byte of each filled
        // halfword is zero, just as it is when the renderer reads at CCI 8.
        let list = vec![
            0x3f10_027f, // SET_COLOR_IMAGE RGBA16, width 640
            LOW_CURRENT_FB,
            0x2d00_0000, // SET_SCISSOR (0, 0) to (639.0, 240.0)
            0x009f_c3c0,
            0x2f30_0000, // SET_OTHER_MODES, FILL cycle
            0,
            0x3700_0000, // SET_FILL_COLOR
            0x0001_0001,
            0x3600_c000, // FILL_RECTANGLE (0, 0) to (3, 0)
            0,
            0x2900_0000, // SYNC_FULL
            0,
        ];
        let mut guest = Guest::default().video();
        guest.code.push(0x3c08_a020); // lui t0, uncached chip ID 2 RAM
        for (index, word) in GUARDED_WORDS.into_iter().enumerate() {
            guest.code.extend(store(0x1ffc + 4 * index as u32, word));
        }
        guest.code.push(0x3c08_a3f0); // lui t0, chip registers
        guest.code.extend(store(0x080c, 0x46c0_c040)); // chip ID 2 Mode, manual CCI 8
        guest.code.push(0x3c08_a410); // lui t0, DPC
        // The same command must still publish to a stable target while
        // a different chip supplies filtered input to the mirror.
        let mut stable = list.clone();
        stable[1] = FB;
        let mut address = RDP_LIST;
        for commands in [stable, list] {
            let end = address + 4 * commands.len() as u32;
            guest.code.extend(store(0, address));
            guest.code.extend(store(4, end));
            guest.data.push((address, commands));
            address = end;
        }

        let hardware = LaunchHardware {
            expansion_pak: true,
            ..LaunchHardware::default()
        };
        let mut session =
            CartridgeSession::boot_with_hardware(guest.idle().image(), None, hardware).unwrap();
        let renderer = Renderer::with_expansion_pak().unwrap();
        eprintln!("paraLLEl-RDP device: {}", renderer.rdp().device());
        assert!(session.attach_renderer(renderer));
        let result = (0..4)
            .map(|_| session.run_field(ControllerState::default()))
            .find(|field| *field != CartridgeField::NoField);
        assert_eq!(
            result,
            Some(CartridgeField::Halted(Halt::Render(
                RenderError::AmbiguousRdramWrite
            )))
        );
        assert_eq!(
            session.machine().observe_word(PhysicalAddress(FB)),
            Some(0x0001_0001),
            "the earlier stable fill was published"
        );
        let expected = GUARDED_WORDS.map(u32::to_be_bytes).concat();
        assert_eq!(
            session
                .machine()
                .observe_bytes(PhysicalAddress(LOW_CURRENT_FB - 4), expected.len()),
            Some(expected.as_slice()),
            "the framebuffer and both guards retain their raw bytes"
        );
    }

    #[test]
    fn restoring_a_renderer_replays_rdp_rgb_dither() {
        const LIST: u32 = RDP_LIST + 0x60;
        const WIDTH: u32 = 640;
        const EDGE: u32 = 24;
        const INSET: u32 = EDGE + 2;
        const END: u32 = EDGE + 16;
        const INNER: usize = (END - 2 - INSET) as usize;
        // The first primitive fills the framebuffer. The second uses the
        // same binding and scissor after the checkpoint. RGB dither is
        // random (selector 2), alpha dither off (selector 3). The 1-cycle
        // blender uses the fully covered primitive and writes full coverage.
        // Command fields follow N64brew "Reality Display Processor/Commands"
        // revision 5947.
        let (lower, upper) = (EDGE * 4, END * 4);
        let list = vec![
            0x2f00_00b0, // SET_OTHER_MODES: 1-cycle, random RGB dither
            0x0000_0208, // coverage zap and antialias enable
            0x3cff_ffff, // SET_COMBINE: primitive color and alpha
            0xfffd_f6fb,
            0x3a00_0000, // SET_PRIM_COLOR: 100 in each RGB channel
            0x6464_64ff,
            0x3600_0000 | upper << 12 | upper, // FILL_RECTANGLE
            lower << 12 | lower,
            0x2900_0000, // SYNC_FULL
            0,
        ];
        let mut guest = Guest::default().video().fill(0x0001_0001);
        guest.code.extend([
            0x3c0a_000f, // t2 = 1,000,000: about 2.5 fields of delay
            0x354a_4240,
            0x254a_ffff, // loop: addiu t2, t2, -1
            0x1540_fffe, // bne t2, zero, loop
            0,
            0x3c08_a410, // t0 = DPC
        ]);
        guest.code.extend(store(0x00, LIST));
        guest.code.extend(store(0x04, LIST + 4 * list.len() as u32));
        guest.data.push((LIST, list));
        let mut session = guest.idle().boot();
        let renderer = Renderer::new().unwrap();
        eprintln!("paraLLEl-RDP device: {}", renderer.rdp().device());
        assert!(session.attach_renderer(renderer));

        let field = |session: &mut CartridgeSession| {
            assert_eq!(
                session.run_field(ControllerState::default()),
                CartridgeField::Field
            );
        };
        let pixel = |session: &CartridgeSession, x: u32, y: u32| {
            let address = PhysicalAddress(FB + 2 * (y * WIDTH + x));
            let bytes = session.machine().observe_bytes(address, 2).unwrap();
            u16::from_be_bytes(bytes.try_into().unwrap())
        };
        field(&mut session);
        assert_eq!(pixel(&session, INSET, INSET), 1, "before the second draw");
        let snapshot = session.snapshot().unwrap();
        let mut fields = 0;
        while pixel(&session, INSET, INSET) == 1 {
            field(&mut session);
            fields += 1;
            assert!(fields < 6, "the second draw ran");
        }
        assert_eq!(pixel(&session, EDGE - 2, INSET), 1, "outside the draw");

        let observe = |session: &CartridgeSession| {
            let mut pixels = Vec::with_capacity(INNER * INNER);
            let mut hidden = Vec::with_capacity(INNER * INNER);
            for y in INSET..END - 2 {
                for x in INSET..END - 2 {
                    pixels.push(pixel(session, x, y));
                }
                let mut row = [0; INNER];
                assert!(
                    session
                        .machine()
                        .read_hidden_rdram_for_rdp(FB + 2 * (y * WIDTH + INSET), &mut row)
                );
                hidden.extend(row);
            }
            (pixels, hidden)
        };
        let (expected, expected_hidden) = observe(&session);
        let digest = session.machine().state_digest();
        // A channel of 100 dithers to the adjacent 5-bit levels 12 and 13.
        // No particular noise pattern is required for the first run.
        let mut levels = [false; 2];
        for &word in &expected {
            for channel in [word >> 11, word >> 6 & 31, word >> 1 & 31] {
                assert!((12..=13).contains(&channel), "color word {word:#06x}");
                levels[(channel - 12) as usize] = true;
            }
            assert_eq!(word & 1, 1, "color coverage bit");
        }
        assert_eq!(levels, [true; 2], "RDP RGB dither uses both levels");
        assert_eq!(expected_hidden, vec![0b11; INNER * INNER]);

        session.restore(&snapshot).unwrap();
        for _ in 0..fields {
            field(&mut session);
        }
        let (actual, actual_hidden) = observe(&session);
        assert_eq!(actual_hidden, expected_hidden);
        assert!(
            actual == expected,
            "restored RDP RGB dither differs in RDRAM"
        );
        assert_eq!(session.machine().state_digest(), digest);
    }

    /// A state taken between two submissions restores into another session
    /// with a fresh renderer, which then draws the second submission exactly
    /// as the uninterrupted session does. The second submission uses two
    /// COPY-mode texture rectangles. They rely on the first submission's
    /// color image, scissor, modes, tile coordinates and loaded TMEM.
    /// Command fields follow N64brew "Reality Display Processor/Commands"
    /// rev. 5947, as in `each_submission_reads_what_the_cpu_wrote_since_the_last`.
    #[test]
    fn a_restored_renderer_draws_with_the_state_and_tmem_of_the_snapshot() {
        const TEX: u32 = 0x0020_0000;
        const LIST_2: u32 = RDP_LIST + 0x60;
        const LINE: u32 = 10;
        let first = vec![
            0x3f10_027f, // SET_COLOR_IMAGE RGBA 16-bit, width 640
            FB,
            0x2d00_0000, // SET_SCISSOR (0, 0) to (639.0, 240.0)
            0x009f_c3c0,
            0x2f20_0000, // SET_OTHER_MODES, COPY cycle
            0,
            0x3d10_0001, // SET_TEXTURE_IMAGE RGBA 16-bit, width 2
            TEX,
            0x3510_0200, // SET_TILE RGBA 16-bit, line 1, TMEM 0, tile 0
            0,
            0x3400_0000, // LOAD_TILE tile 0, (0, 0) to (1, 0)
            0x0000_4000,
            0x3510_0200, // SET_TILE tile 1, same RGBA16 TMEM as tile 0
            0x0100_0000,
            0x3200_0000, // SET_TILE_SIZE tile 1, (0, 0) to (1, 0)
            0x0100_4000,
            0x3400_4000, // LOAD_TILE tile 1, (1, 0) to (0, 0): no texels
            0x0100_0000,
            0x2900_0000, // SYNC_FULL
            0,
        ];
        let second = vec![
            0x2400_0000 | (LINE * 4 + 4),   // TEXTURE_RECTANGLE to (0, LINE + 1)
            LINE * 4,                       // tile 0 from (0, LINE)
            0,                              // s = t = 0
            0x1000_0400,                    // dsdx 4.0 (COPY), dtdy 1.0
            0x2400_0000 | ((LINE + 3) * 4), // TEXTURE_RECTANGLE to (0, LINE + 3)
            0x0100_0000 | ((LINE + 2) * 4), // tile 1 from (0, LINE + 2)
            0x0020_0000,                    // s = 1, t = 0
            0x1000_0400,                    // dsdx 4.0 (COPY), dtdy 1.0
            0x2900_0000,                    // SYNC_FULL
            0,
        ];
        let submit = |code: &mut Vec<u32>, list: u32, words: usize| {
            code.push(0x3c08_a410); // lui t0, DPC
            code.extend(store(0x00, list));
            code.extend(store(0x04, list + 4 * words as u32));
        };
        let mut guest = Guest::default().video();
        guest.code.push(0x3c08_a020); // lui t0, uncached TEX
        guest.code.extend(store(0, 0xf801_07c1)); // red at S=0, green at S=1
        submit(&mut guest.code, RDP_LIST, first.len());
        guest.code.extend([
            0x3c0a_000f, // t2 = 1,000,000: about 2.5 fields of delay
            0x354a_4240,
            0x254a_ffff, // loop: addiu t2, t2, -1
            0x1540_fffe, // bne t2, zero, loop
            0,
        ]);
        submit(&mut guest.code, LIST_2, second.len());
        guest.data.push((RDP_LIST, first));
        guest.data.push((LIST_2, second));
        let guest = guest.idle();

        let pixel = |session: &CartridgeSession| {
            session
                .machine()
                .observe_bytes(PhysicalAddress(FB + 2 * 640 * LINE), 2)
                .map(<[u8]>::to_vec)
        };
        let moved_origin_pixel = |session: &CartridgeSession| {
            session
                .machine()
                .observe_bytes(PhysicalAddress(FB + 2 * 640 * (LINE + 2)), 2)
                .map(<[u8]>::to_vec)
        };
        let field = |session: &mut CartridgeSession| {
            assert_eq!(
                session.run_field(ControllerState::default()),
                CartridgeField::Field
            );
        };
        let mut session = guest.boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        let mut fields = 0;
        while session.machine().rdp_state().unwrap().commands.is_empty() {
            field(&mut session);
            fields += 1;
            assert!(fields < 4, "the first submission ran");
        }
        assert_eq!(pixel(&session), Some(vec![0, 0]), "before the second");
        let snapshot = session.snapshot().unwrap();
        let mut after = 0;
        while pixel(&session) == Some(vec![0, 0]) {
            field(&mut session);
            after += 1;
            assert!(after < 6, "the second submission ran");
        }
        assert_eq!(pixel(&session), Some(vec![0xf8, 0x01]), "the loaded texel");
        // Tile 1's empty load moved SL to 1. At image S=1 the ordinary and
        // restored renderers must both sample its original red TMEM texel.
        assert_eq!(moved_origin_pixel(&session), Some(vec![0xf8, 0x01]));
        let frame = session.frame().unwrap().pixel(0, LINE);

        let mut restored = guest.boot();
        assert!(restored.attach_renderer(Renderer::new().unwrap()));
        assert_eq!(restored.restore(&snapshot), Ok(()));
        assert!(restored.frame().is_none(), "the frame waits for a field");
        for _ in 0..after {
            field(&mut restored);
        }
        assert_eq!(pixel(&restored), Some(vec![0xf8, 0x01]));
        assert_eq!(moved_origin_pixel(&restored), Some(vec![0xf8, 0x01]));
        assert_eq!(
            restored.machine().state_digest(),
            session.machine().state_digest()
        );
        assert_eq!(restored.frame().unwrap().pixel(0, LINE), frame);

        // Restoring into the session that already drew replaces its renderer
        // state and frame too.
        let digest = session.machine().state_digest();
        assert_eq!(session.restore(&snapshot), Ok(()));
        assert!(session.frame().is_none());
        assert_eq!(pixel(&session), Some(vec![0, 0]));
        for _ in 0..after {
            field(&mut session);
        }
        assert_eq!(pixel(&session), Some(vec![0xf8, 0x01]));
        assert_eq!(session.machine().state_digest(), digest);
        assert_eq!(session.frame().unwrap().pixel(0, LINE), frame);
    }

    /// paraLLEl-RDP's power-on tile is 16-bit with no clamp flags, which no
    /// Set Tile produces (`TileMeta` in `rdp_common.hpp`). A guest whose
    /// second submission loads 16-bit texels through tile 0, never set, must
    /// still be able to after a restore, which uploads TMEM through tile 0.
    /// The test does not sample the tile;
    /// `a_restore_samples_a_never_set_tile_0_as_before` does.
    #[test]
    fn a_restore_leaves_tiles_the_guest_never_set_at_power_on() {
        const TEX: u32 = 0x0020_0000;
        const LIST_2: u32 = RDP_LIST + 0x60;
        let first = vec![
            0x3d10_0001, // SET_TEXTURE_IMAGE RGBA 16-bit, width 2
            TEX,
            0x3510_0200, // SET_TILE RGBA 16-bit, line 1, TMEM 0, tile 3
            0x0300_0000,
            0x3400_0000, // LOAD_TILE tile 3, (0, 0) to (1, 0)
            0x0300_4000,
            0x2900_0000, // SYNC_FULL
            0,
        ];
        let second = vec![
            0x3d10_0001, // SET_TEXTURE_IMAGE RGBA 16-bit, width 2, at TEX + 8
            TEX + 8,
            0x3300_0000, // LOAD_BLOCK tile 0, texels 0..=15, dxt 0
            0x0000_f000,
            0x2900_0000, // SYNC_FULL
            0,
        ];
        let submit = |code: &mut Vec<u32>, list: u32, words: usize| {
            code.push(0x3c08_a410); // lui t0, DPC
            code.extend(store(0x00, list));
            code.extend(store(0x04, list + 4 * words as u32));
        };
        let mut guest = Guest::default().video();
        guest.code.push(0x3c08_a020); // lui t0, uncached TEX
        guest.code.extend(store(0, 0xf801_f801));
        guest.code.extend(store(8, 0x1234_5678));
        submit(&mut guest.code, RDP_LIST, first.len());
        guest.code.extend([
            0x3c0a_000f, // t2 = 1,000,000: about 2.5 fields of delay
            0x354a_4240,
            0x254a_ffff, // loop: addiu t2, t2, -1
            0x1540_fffe, // bne t2, zero, loop
            0,
        ]);
        submit(&mut guest.code, LIST_2, second.len());
        guest.data.push((RDP_LIST, first));
        guest.data.push((LIST_2, second));
        let guest = guest.idle();
        let field = |session: &mut CartridgeSession| {
            assert_eq!(
                session.run_field(ControllerState::default()),
                CartridgeField::Field
            );
        };
        let tmem =
            |session: &CartridgeSession| session.machine().rdp_state().unwrap().tmem[..8].to_vec();
        let mut session = guest.boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        let mut fields = 0;
        while tmem(&session) == [0; 8] {
            field(&mut session);
            fields += 1;
            assert!(fields < 4, "the first load ran");
        }
        assert_eq!(tmem(&session), [0xf8, 0x01, 0xf8, 0x01, 0, 0, 0, 0]);
        let snapshot = session.snapshot().unwrap();
        let mut after = 0;
        while tmem(&session)[0] == 0xf8 {
            field(&mut session);
            after += 1;
            assert!(after < 6, "the second load ran");
        }
        // The power-on tile loads 16-bit texels from TEX + 8.
        assert_eq!(tmem(&session), [0x12, 0x34, 0x56, 0x78, 0, 0, 0, 0]);

        let mut restored = guest.boot();
        assert!(restored.attach_renderer(Renderer::new().unwrap()));
        assert_eq!(restored.restore(&snapshot), Ok(()));
        for _ in 0..after {
            field(&mut restored);
        }
        assert_eq!(
            restored.machine().state_digest(),
            session.machine().state_digest()
        );
    }

    /// A guest that never sets tile 0 but samples it must draw the same after
    /// a restore. The restore uploads TMEM through tile 0 and leaves that
    /// tile's settings (paraLLEl-RDP's power-on tile: RGBA 16-bit, TMEM 0,
    /// no clamp flags, mask 0) and its size (power-on zeros) as they were. The
    /// first submission loads four texels through tile 3. The second draws a
    /// 1-cycle TEXEL0 texture rectangle from tile 0 over S 0 to 7. That
    /// separates the power-on tile from a mask-0 Set Tile, which clamps: an
    /// RGBA 16-bit Set Tile 0 with mask 0 in the restore makes every pixel
    /// red. It does not separate masks of 3 or more without clamping. The
    /// size is not checked: an unclamped tile uses only its upper-left
    /// corner, which is 0 with or without the restore's Set Tile Size.
    #[test]
    fn a_restore_samples_a_never_set_tile_0_as_before() {
        const TEX: u32 = 0x0020_0000;
        const LIST_2: u32 = RDP_LIST + 0x60;
        const LINE: u32 = 10;
        let first = vec![
            0x3f10_027f, // SET_COLOR_IMAGE RGBA 16-bit, width 640
            FB,
            0x2d00_0000, // SET_SCISSOR (0, 0) to (639.0, 240.0)
            0x009f_c3c0,
            0x3d10_0003, // SET_TEXTURE_IMAGE RGBA 16-bit, width 4
            TEX,
            0x3510_0200, // SET_TILE RGBA 16-bit, line 1, TMEM 0, tile 3
            0x0300_0000,
            0x3400_0000, // LOAD_TILE tile 3, (0, 0) to (3, 0)
            0x0300_c000,
            0x2900_0000, // SYNC_FULL
            0,
        ];
        let second = vec![
            0x2f00_0cf0, // SET_OTHER_MODES 1-cycle, RGB texel conversion bypass, no dither
            0,
            0x3cff_ffff, // SET_COMBINE_MODE: TEXEL0 in RGB and alpha
            0xfffc_f279,
            0x2400_0000 | (8 * 4) << 12 | ((LINE + 1) * 4), // TEXTURE_RECTANGLE to (8, LINE + 1)
            LINE * 4,                                       // tile 0 from (0, LINE)
            0,                                              // s = t = 0
            0x0400_0400,                                    // dsdx = dtdy = 1.0
            0x2900_0000,                                    // SYNC_FULL
            0,
        ];
        let submit = |code: &mut Vec<u32>, list: u32, words: usize| {
            code.push(0x3c08_a410); // lui t0, DPC
            code.extend(store(0x00, list));
            code.extend(store(0x04, list + 4 * words as u32));
        };
        let mut guest = Guest::default().video();
        guest.code.push(0x3c08_a020); // lui t0, uncached TEX
        guest.code.extend(store(0, 0xf801_07c1)); // red, green
        guest.code.extend(store(4, 0x003f_ffff)); // blue, white
        submit(&mut guest.code, RDP_LIST, first.len());
        guest.code.extend([
            0x3c0a_000f, // t2 = 1,000,000: about 2.5 fields of delay
            0x354a_4240,
            0x254a_ffff, // loop: addiu t2, t2, -1
            0x1540_fffe, // bne t2, zero, loop
            0,
        ]);
        submit(&mut guest.code, LIST_2, second.len());
        guest.data.push((RDP_LIST, first));
        guest.data.push((LIST_2, second));
        let guest = guest.idle();

        let pixels = |session: &CartridgeSession| {
            session
                .machine()
                .observe_bytes(PhysicalAddress(FB + 2 * 640 * LINE), 16)
                .map(<[u8]>::to_vec)
                .unwrap()
        };
        let field = |session: &mut CartridgeSession| {
            assert_eq!(
                session.run_field(ControllerState::default()),
                CartridgeField::Field
            );
        };
        let mut session = guest.boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        let mut fields = 0;
        while session.machine().rdp_state().unwrap().tmem[..8] == [0; 8] {
            field(&mut session);
            fields += 1;
            assert!(fields < 4, "the load ran");
        }
        assert_eq!(pixels(&session), [0; 16], "before the second");
        let snapshot = session.snapshot().unwrap();
        let mut after = 0;
        while pixels(&session) == [0; 16] {
            field(&mut session);
            after += 1;
            assert!(after < 6, "the second submission ran");
        }
        // The four texels, then zero TMEM: the power-on tile neither clamps
        // to its zero size nor wraps. A Set Tile with mask 0 would clamp
        // (angrylion and paraLLEl-RDP), repeating red. Bit 0 of every pixel
        // is its coverage bit, set at full coverage.
        let drawn = pixels(&session);
        let mut expected = vec![0xf8, 0x01, 0x07, 0xc1, 0x00, 0x3f, 0xff, 0xff];
        expected.extend([0x00, 0x01].repeat(4));
        assert_eq!(drawn, expected);

        let mut restored = guest.boot();
        assert!(restored.attach_renderer(Renderer::new().unwrap()));
        assert_eq!(restored.restore(&snapshot), Ok(()));
        for _ in 0..after {
            field(&mut restored);
        }
        assert_eq!(pixels(&restored), drawn);
        assert_eq!(
            restored.machine().state_digest(),
            session.machine().state_digest()
        );
    }

    /// paraLLEl-RDP's power-on texture image is 4-bit, and it refuses any load
    /// from one ("4-bit VRAM pointer" in `rdp_renderer.cpp`). A restore of a
    /// state with zero TMEM must keep that image: a load without a Set
    /// Texture Image still loads nothing afterwards.
    #[test]
    fn a_restore_keeps_the_power_on_texture_image() {
        let list = vec![
            0x3300_0000, // LOAD_BLOCK tile 0, texels 0..=15, dxt 0
            0x0000_f000,
            0x2900_0000, // SYNC_FULL
            0,
        ];
        let mut guest = Guest::default().video();
        guest.code.push(0x3c08_a000); // lui t0, uncached RDRAM
        guest.code.extend(store(0, 0x1234_5678)); // what a 16-bit image at 0 would load
        guest.code.push(0x3c08_a410); // lui t0, DPC
        guest.code.extend(store(0x00, RDP_LIST));
        guest
            .code
            .extend(store(0x04, RDP_LIST + 4 * list.len() as u32));
        guest.data.push((RDP_LIST, list));
        let guest = guest.idle();
        let run = |session: &mut CartridgeSession| {
            let mut fields = 0;
            while session.machine().rdp_state().unwrap().commands.is_empty() {
                assert_eq!(
                    session.run_field(ControllerState::default()),
                    CartridgeField::Field
                );
                fields += 1;
                assert!(fields < 4, "the load ran");
            }
            assert_eq!(
                session.machine().rdp_state().unwrap().tmem,
                &[0; pinch64_core::RDP_TMEM_BYTES]
            );
        };
        let mut session = guest.boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        let snapshot = session.snapshot().unwrap();
        run(&mut session);
        assert_eq!(session.restore(&snapshot), Ok(()));
        run(&mut session);
    }

    /// Nine 1 MiB transfers of zero (No Op) commands exceed the core's
    /// capture budget of 2^20 doublewords before the fill's submission, so
    /// the renderer cannot complete it and the submission stays pending.
    fn pending_capture() -> Guest {
        Guest::default()
            .video()
            .tap(|code| {
                code.push(0x3c08_a410); // lui t0, DPC
                code.push(0x340b_0009); // ori t3, zero, 9
                code.extend(store(0x00, 0x0020_0000)); // loop: DPC_START
                code.extend(store(0x04, 0x0030_0000)); // DPC_END
                code.push(0x256b_ffff); // addiu t3, t3, -1
                code.push(0x1560_fff8); // bne t3, zero, loop
                code.push(0);
            })
            .fill_red()
            .idle()
    }

    #[test]
    fn a_session_halted_with_a_submission_pending_offers_no_state() {
        let mut session = pending_capture().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Halted(Halt::Render(RenderError::IncompleteCapture))
        );
        assert!(session.machine().rdp_output_pending());
        assert!(session.snapshot().is_none());
        assert!(session.encoded_snapshot_parts().is_none());
    }

    #[test]
    fn restoring_over_a_pending_submission_discards_it() {
        let mut session = pending_capture().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        session.enable_rdp_draws();
        let checkpoint = session.snapshot().unwrap();
        let start = session.machine().state_digest();
        let fb = |session: &CartridgeSession| {
            session
                .machine()
                .observe_bytes(PhysicalAddress(FB), 2)
                .map(<[u8]>::to_vec)
        };
        // RDRAM is unmapped until the boot code configures RI.
        let at_boot = fb(&session);

        let halted = CartridgeField::Halted(Halt::Render(RenderError::IncompleteCapture));
        assert_eq!(session.run_field(ControllerState::default()), halted);
        assert!(session.machine().rdp_output_pending());
        let pending = session.machine().state_digest();
        let unfilled = fb(&session);
        assert!(unfilled.is_some());
        assert_ne!(unfilled.as_deref(), Some([0xf8, 0x01].as_slice()));

        // Neither the fill nor the pending state reaches the restored
        // machine, whose digest covers RAM and the DPC output stage. The
        // halted renderer is replaced, so its draw counts are gone.
        assert_eq!(session.restore(&checkpoint), Ok(()));
        assert_eq!(session.halted(), None);
        assert!(!session.machine().rdp_output_pending());
        assert_eq!(session.machine().state_digest(), start);
        assert_eq!(fb(&session), at_boot);
        assert!(session.take_rdp_draws().is_none());
        assert!(session.snapshot().is_some());

        // The rebuilt renderer replays the same capture from the checkpoint.
        assert_eq!(session.run_field(ControllerState::default()), halted);
        assert!(session.machine().rdp_output_pending());
        assert_eq!(session.machine().state_digest(), pending);
        assert_eq!(fb(&session), unfilled);
    }

    #[test]
    fn reset_keeps_the_renderer_attached() {
        let mut session = Guest::default().video().fill_red().idle().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        let first = session.machine().state_digest();
        let frame = session.frame().unwrap().clone();
        session.reset();
        // Fresh RDP state: no frame until the next field start.
        assert!(session.frame().is_none());
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        assert_eq!(session.machine().state_digest(), first);
        assert_eq!(session.frame(), Some(&frame));
    }

    /// Poll MI_INTR.DP, then clear the DP interrupt through MI_MODE, so that
    /// the next wait observes a later fill. Keep the VI off in these DMA
    /// tests until the copies finish. A field start during a fill can
    /// publish the deferred pixels before the DMA gets to observe them.
    const WAIT_FOR_DP: [u32; 7] = [
        0x3c08_a430, // lui t0, MI
        0x8d09_0008, // poll MI_INTR.DP
        0x3129_0020,
        0x1120_fffd,
        0,
        0x3409_0800, // MI_MODE: clear the DP interrupt
        0xad09_0000,
    ];

    #[test]
    fn pi_dma_is_the_first_observer_of_a_fill() {
        // Each PI transfer follows its own fill and DP interrupt, with no
        // CPU load of the framebuffer between. PI_RD_LEN copies the first
        // eight fill bytes to SRAM; after a second fill, PI_WR_LEN copies
        // eight cartridge bytes over the next eight.
        const SOURCE: u32 = SRAM_RECORD;
        // The IPL3 copies cartridge 0x1000 onward to SEGMENT.
        const SOURCE_PI: u32 = 0x1000_1000 + SOURCE - SEGMENT;
        let pi_copy = |dram: u32, cart: u32, length_register: u32| {
            [
                0x3c08_a460,              // lui t0, PI
                0x3c09_0000 | cart >> 16, // t1 = cartridge address
                0x3529_0000 | cart & 0xffff,
                0x3c0a_0000 | dram >> 16, // t2 = RDRAM address
                0x354a_0000 | dram & 0xffff,
                0xad0a_0000, // PI_DRAM_ADDR
                0xad09_0004, // PI_CART_ADDR
                0x340b_0007, // eight bytes minus one
                0xad0b_0000 | length_register,
                0x8d0c_0010, // poll PI_STATUS.DMA_BUSY
                0x318c_0001,
                0x1580_fffd,
                0,
                0x340c_0002,
                0xad0c_0010, // clear the PI interrupt
            ]
        };
        let submit = Guest::default().fill(0xf801_07c0).code;
        let mut guest = Guest::default().fill(0xf801_07c0);
        guest.save_code = Some(SRAM_32K);
        guest.code.extend(WAIT_FOR_DP);
        guest.code.extend(pi_copy(FB, 0x0800_0000, 0x08)); // PI_RD_LEN: RDRAM to SRAM
        guest.code.extend(&submit);
        guest.code.extend(WAIT_FOR_DP);
        guest.code.extend(pi_copy(FB + 8, SOURCE_PI, 0x0c)); // PI_WR_LEN: cartridge to RDRAM
        guest.data.push((SOURCE, vec![0x1023_4567, 0x89ab_cdef]));
        let mut session = guest.video().idle().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );

        let fill = [0xf8, 0x01, 0x07, 0xc0, 0xf8, 0x01, 0x07, 0xc0];
        assert_eq!(session.save().unwrap()[..8], fill);
        let record = [0x10, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
        let machine = session.machine();
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(FB), 16),
            Some([fill, record].concat().as_slice())
        );
        // The fill gives each pixel both hidden bits of its alpha (3, 0).
        // The DMA bytes follow ares' PI DMA (comparator evidence, ares
        // 99a40a4 `n64/pi/dma.cpp` `write<Byte>`, `n64/rdram/hidden.hpp`):
        // an even byte clears the high bit and an odd byte sets the low bit
        // to its LSB, which is 1 for every odd record byte.
        let mut hidden = [9; 8];
        assert!(machine.read_hidden_rdram_for_rdp(FB, &mut hidden));
        assert_eq!(hidden, [3, 0, 3, 0, 1, 1, 1, 1]);
    }

    #[test]
    fn si_dma_is_the_first_observer_of_a_fill() {
        // Each SI transfer follows its own fill and DP interrupt, with no
        // CPU load of the framebuffer between. SI_PIF_AD_WR64B copies the
        // first 64 bytes of a fill to PIF RAM; after a second fill in
        // another color, SI_PIF_AD_RD64B copies them back over the next 64.
        // The first color ends in a zero byte, so PIF RAM holds no command
        // bits and the PIF returns the block unchanged.
        const FIRST: u32 = 0x5a3c_9600;
        const SECOND: u32 = 0xf801_07c0;
        let si_copy = |dram: u32, register: u32| {
            [
                0x3c08_a480,              // lui t0, SI
                0x3c09_0000 | dram >> 16, // t1 = RDRAM address
                0x3529_0000 | dram & 0xffff,
                0xad09_0000, // SI_DRAM_ADDR
                0x3c0a_1fc0, // t2 = PIF RAM
                0x354a_07c0,
                0xad0a_0000 | register,
                0x8d09_0018, // poll SI busy bits
                0x3129_0003,
                0x1520_fffd,
                0,
                0xad00_0018, // acknowledge SI
            ]
        };
        let submit = Guest::default().fill(FIRST).code;
        let mut guest = Guest::default().fill(FIRST);
        guest.code.extend(WAIT_FOR_DP);
        guest.code.extend(si_copy(FB, 0x10)); // SI_PIF_AD_WR64B: RDRAM to PIF RAM
        guest.code.push(0x3c08_a000); // lui t0, uncached RDRAM
        guest.code.extend(store(RDP_LIST + 28, SECOND)); // word 7 of `fill`'s list: SET_FILL_COLOR data
        guest.code.extend(&submit);
        guest.code.extend(WAIT_FOR_DP);
        guest.code.extend(si_copy(FB + 64, 0x04)); // SI_PIF_AD_RD64B: PIF RAM to RDRAM
        let mut session = guest.video().idle().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );

        let words = |color: u32| color.to_be_bytes().repeat(16);
        assert_eq!(
            session.machine().observe_bytes(PhysicalAddress(FB), 192),
            Some(
                [words(SECOND), words(FIRST), words(SECOND)]
                    .concat()
                    .as_slice()
            )
        );
    }

    #[test]
    fn a_pending_si_read_lands_over_a_later_fill() {
        // SI_PIF_AD_RD64B starts a controller read into the framebuffer,
        // then a one-line fill covers that destination. Issued right after
        // the WR64B completes, a one-controller RD64B takes 42,254-42,558
        // Count to MI.SI on the console, and never under 17,267 (Accu64
        // 19fdb25 docs/qualification/si.md L1370-1382). Its eight RDRAM
        // bursts land in the last ~1.7k Count before the IRQ (L766-772).
        // This fill ends long before, so the PIF frame replaces every fill
        // byte it overlaps and the fill stays around it. A neutral pad
        // replies with zeros.
        const FIRST: u32 = 0x5a3c_9600;
        const SECOND: u32 = 0xf801_07c0;
        let submit = Guest::default().fill(FIRST).code;
        let mut guest = Guest::default().fill(FIRST);
        guest.code.extend(WAIT_FOR_DP);
        guest.code.extend([
            0x3c08_a480,              // lui t0, SI
            0x3409_0000 | POLL_FRAME, // t1 = frame
            0xad09_0000,              // SI_DRAM_ADDR
            0x3c0a_1fc0,              // t2 = PIF RAM
            0x354a_07c0,
            0xad0a_0010, // SI_PIF_AD_WR64B: frame to PIF RAM
            0x8d09_0018, // poll SI busy bits
            0x3129_0003,
            0x1520_fffd,
            0,
            0xad00_0018, // acknowledge SI
            0x3c09_0000 | (FB + 64) >> 16,
            0x3529_0000 | (FB + 64) & 0xffff,
            0xad09_0000, // SI_DRAM_ADDR = FB + 64
            0xad0a_0004, // SI_PIF_AD_RD64B: left running
        ]);
        guest.code.push(0x3c08_a000); // lui t0, uncached RDRAM
        guest.code.extend(store(RDP_LIST + 28, SECOND)); // SET_FILL_COLOR data
        // FILL_RECTANGLE (0, 0) to (95, 0): the first 192 bytes only.
        guest.code.extend(store(RDP_LIST + 32, 0x3617_c000));
        guest.code.extend(&submit);
        guest.code.extend(WAIT_FOR_DP);
        guest.code.extend([
            0x3c08_a480,         // lui t0, SI
            0x8d09_0018,         // read SI_STATUS after the DP interrupt
            0x3c0a_a000,         // t2 = uncached RDRAM
            0xad49_0000 | REPLY, // sw t1, REPLY(t2): the read is still busy
            0x8d09_0018,         // poll SI busy bits
            0x3129_0003,
            0x1520_fffd,
            0,
            0xad00_0018, // acknowledge SI
        ]);
        guest.data.push((POLL_FRAME, pif_frame(&[1, 4, 1], 4))); // read buttons
        let mut session = guest.video().idle().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );

        let busy = session.machine().observe_word(PhysicalAddress(REPLY));
        assert!(busy.is_some_and(|status| status & 3 != 0), "{busy:x?}");
        let bytes = session
            .machine()
            .observe_bytes(PhysicalAddress(FB), 256)
            .unwrap();
        let fill = |color: u32| color.to_be_bytes().repeat(16);
        assert_eq!(bytes[..64], fill(SECOND));
        // The reply, then zeros through byte 62. Byte 63 holds PIF status.
        assert_eq!(bytes[64..72], [1, 4, 1, 0, 0, 0, 0, 0xfe]);
        assert_eq!(bytes[72..127], [0; 55]);
        assert_eq!(bytes[128..192], fill(SECOND));
        assert_eq!(bytes[192..], fill(FIRST));
    }

    #[test]
    fn ai_dma_is_the_first_observer_of_a_fill() {
        // The AI's only buffer follows a fill and its DP interrupt, with no
        // CPU load of the framebuffer between, and plays the fill: each
        // frame is the color's two pixels as left and right samples.
        const COLOR: u32 = 0x1234_8765;
        const FRAMES: u32 = 100;
        let mut guest = Guest::default().fill(COLOR);
        guest.code.extend(WAIT_FOR_DP);
        guest.code.push(0x3c08_a450); // lui t0, AI
        for (offset, value) in [
            (0x10, PCM_DACRATE),
            (0x14, 15),
            (0x08, 1), // AI_CONTROL: DMA on
            (0x00, FB),
            (0x04, 4 * FRAMES),
        ] {
            guest.code.extend(store(offset, value));
        }
        guest.code.extend([
            // An empty FIFO interrupts on submission. Wait for AI_LEN
            // to reach zero after the last sample before enabling video.
            0x8d09_0004, // lw t1, AI_LEN(t0)
            0x1520_fffe, // bnez t1, poll
            0,
        ]);
        let mut session = guest.video().idle().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        let played: Vec<[i16; 2]> = pcm_fields(&mut session, 2)
            .into_iter()
            .flatten()
            .flat_map(|batch| batch.samples)
            .collect();
        assert_eq!(played, vec![[0x1234, 0x8765_u16 as i16]; FRAMES as usize]);
    }

    #[test]
    fn a_playing_ai_buffer_reads_a_fill_over_its_unread_frames() {
        // The AI starts a silent buffer at the framebuffer, then a fill
        // covers it while it plays. The guest records AI_LEN right after
        // the DP interrupt: every frame after that point (AI_LEN rounds up
        // to eight bytes, so possibly one more) plays the fill. The fill
        // joins no deferred output while the AI's unread frames overlap it.
        const COLOR: u32 = 0x1234_8765;
        const FRAMES: u32 = 1000;
        let mut guest = Guest::default();
        guest.code.push(0x3c08_a450); // lui t0, AI
        for (offset, value) in [
            (0x10, PCM_DACRATE),
            (0x14, 15),
            (0x08, 1), // AI_CONTROL: DMA on
            (0x00, FB),
            (0x04, 4 * FRAMES),
        ] {
            guest.code.extend(store(offset, value));
        }
        let mut guest = guest.fill(COLOR);
        guest.code.extend(WAIT_FOR_DP);
        guest.code.extend([
            0x3c08_a450,         // lui t0, AI
            0x8d09_0004,         // lw t1, AI_LEN(t0)
            0x3c0a_a000,         // t2 = uncached RDRAM
            0xad49_0000 | REPLY, // sw t1, REPLY(t2)
            // Wait for the buffer to end before enabling video, as
            // `ai_dma_is_the_first_observer_of_a_fill` does.
            0x8d09_0004, // poll: lw t1, AI_LEN(t0)
            0x1520_fffe, // bnez t1, poll
            0,
        ]);
        let mut session = guest.video().idle().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        let played: Vec<[i16; 2]> = pcm_fields(&mut session, 2)
            .into_iter()
            .flatten()
            .flat_map(|batch| batch.samples)
            .collect();
        assert_eq!(played.len(), FRAMES as usize);
        let remaining = session
            .machine()
            .observe_bytes(PhysicalAddress(REPLY), 4)
            .map(|bytes| u32::from_be_bytes(bytes.try_into().unwrap()) / 4)
            .unwrap();
        // Frames read between the submission and the interrupt may hold
        // either value; the rest must not see RAM from before the fill.
        let read = (FRAMES - remaining) as usize;
        assert!(read > 0, "the buffer started before the fill completed");
        assert!(
            remaining > 0,
            "the buffer was still playing at the interrupt"
        );
        assert_eq!(
            played[read..],
            vec![[0x1234, 0x8765_u16 as i16]; FRAMES as usize - read]
        );
    }

    #[test]
    fn a_queued_ai_buffer_reads_a_fill_that_completes_before_it_starts() {
        // A silent buffer plays elsewhere while a second one waits in the
        // AI's queue at the framebuffer. A fill covers the queued buffer and
        // completes while the first still plays, so the whole queued buffer
        // plays the fill. The fill joins no deferred output while the
        // queued buffer overlaps it.
        const COLOR: u32 = 0x1234_8765;
        const ACTIVE: u32 = 0x4000;
        const ACTIVE_FRAMES: u32 = 200;
        const QUEUED_FRAMES: u32 = 100;
        let mut guest = Guest::default();
        guest.code.push(0x3c08_a450); // lui t0, AI
        for (offset, value) in [
            (0x10, PCM_DACRATE),
            (0x14, 15),
            (0x08, 1), // AI_CONTROL: DMA on
            (0x00, ACTIVE),
            (0x04, 4 * ACTIVE_FRAMES),
            (0x00, FB),
            (0x04, 4 * QUEUED_FRAMES),
        ] {
            guest.code.extend(store(offset, value));
        }
        let mut guest = guest.fill(COLOR);
        guest.code.extend(WAIT_FOR_DP);
        guest.code.extend([
            0x3c08_a450,         // lui t0, AI
            0x8d09_0004,         // lw t1, AI_LEN(t0)
            0x3c0a_a000,         // t2 = uncached RDRAM
            0xad49_0000 | REPLY, // sw t1, REPLY(t2)
            // Wait for both buffers to end before enabling video.
            0x8d09_0004, // poll: lw t1, AI_LEN(t0)
            0x1520_fffe, // bnez t1, poll
            0,
        ]);
        let mut session = guest.video().idle().boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        let played: Vec<[i16; 2]> = pcm_fields(&mut session, 2)
            .into_iter()
            .flatten()
            .flat_map(|batch| batch.samples)
            .collect();
        // AI_LEN still counted the first buffer at the interrupt: more
        // frames than the queued buffer holds.
        let remaining = session
            .machine()
            .observe_bytes(PhysicalAddress(REPLY), 4)
            .map(|bytes| u32::from_be_bytes(bytes.try_into().unwrap()) / 4)
            .unwrap();
        assert!(
            (QUEUED_FRAMES + 1..ACTIVE_FRAMES).contains(&remaining),
            "{remaining} frames left"
        );
        let silent = vec![[0, 0]; ACTIVE_FRAMES as usize];
        let fill = vec![[0x1234, 0x8765_u16 as i16]; QUEUED_FRAMES as usize];
        assert_eq!(played, [silent, fill].concat());
    }
}

fn pak_byte(session: &CartridgeSession) -> Option<u8> {
    session.controller_pak().map(|pak| pak[PAK_COUNTER])
}

#[test]
fn a_controller_pak_is_read_written_and_kept_across_resets() {
    let guest = Guest::default().write_sram().pak_counter().video().idle();
    let image = guest.image();
    let blank = Box::new([0; CONTROLLER_PAK_BYTES]);
    let mut session = CartridgeSession::boot_with_controller_pak(
        image.clone(),
        None,
        LaunchHardware::default(),
        blank,
    )
    .unwrap();
    assert_eq!(pak_byte(&session), Some(0));
    let field = |session: &mut CartridgeSession| session.run_field(ControllerState::default());
    assert_eq!(field(&mut session), CartridgeField::Field);
    let pak = *session.controller_pak().unwrap();
    assert_eq!(pak[PAK_COUNTER], 1);
    assert!(
        pak[..PAK_COUNTER]
            .iter()
            .chain(&pak[PAK_COUNTER + 1..])
            .all(|&b| b == 0)
    );

    // A reset keeps the pak, and the guest counts on from it.
    session.reset();
    assert_eq!(session_ticks(&session), 0);
    assert_eq!(pak_byte(&session), Some(1));
    let save = session.save().unwrap().to_vec();
    let rebooted = CartridgeSession::boot_with_controller_pak(
        image.clone(),
        Some(save.clone().into()),
        LaunchHardware::default(),
        Box::new(pak),
    )
    .unwrap();
    assert_eq!(
        rebooted.machine().state_digest(),
        session.machine().state_digest()
    );
    assert_eq!(field(&mut session), CartridgeField::Field);
    assert_eq!(pak_byte(&session), Some(2));

    // Booting with another save keeps the pak too, and a snapshot taken
    // before the guest counts restores the pak as it was.
    session.reset_with_save(save.into()).unwrap();
    assert_eq!(pak_byte(&session), Some(2));
    let snapshot = session.snapshot().unwrap();
    assert_eq!(field(&mut session), CartridgeField::Field);
    assert_eq!(pak_byte(&session), Some(3));
    session.restore(&snapshot).unwrap();
    assert_eq!(pak_byte(&session), Some(2));
}

#[test]
fn without_a_controller_pak_nothing_is_stored() {
    let mut session = Guest::default().pak_counter().video().idle().boot();
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::Field
    );
    assert_eq!(session.controller_pak(), None);
    session.reset();
    assert_eq!(session.controller_pak(), None);
}

#[test]
fn reset_with_accessory_inserts_the_supplied_controller_pak() {
    let guest = Guest::default().write_sram().pak_counter().video().idle();
    let mut session = guest.boot();
    assert_eq!(session.controller_pak(), None);
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::Field
    );
    let save = session.save().unwrap().to_vec();
    let mut loaded = Box::new([0; CONTROLLER_PAK_BYTES]);
    loaded[PAK_COUNTER] = 41;
    assert!(
        session
            .reset_with_media(
                Some(vec![0; 16].into()),
                Some(Accessory::ControllerPak(loaded.clone()))
            )
            .is_err()
    );
    assert_eq!(session.controller_pak(), None);
    assert_eq!(session.save(), Some(save.as_slice()));
    session.reset_with_accessory(Some(Accessory::ControllerPak(loaded.clone())));
    assert_eq!(session_ticks(&session), 0);
    assert_eq!(session.save(), Some(save.as_slice()));
    let booted = CartridgeSession::boot_with_controller_pak(
        guest.image(),
        Some(save.into()),
        LaunchHardware::default(),
        loaded,
    )
    .unwrap();
    assert_eq!(
        booted.machine().state_digest(),
        session.machine().state_digest()
    );
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::Field
    );
    assert_eq!(pak_byte(&session), Some(42));
    // Another Pak replaces it.
    session.reset_with_accessory(Some(Accessory::ControllerPak(Box::new(
        [0; CONTROLLER_PAK_BYTES],
    ))));
    assert_eq!(pak_byte(&session), Some(0));
    // A plain reset keeps the replacement, and the guest counts in it.
    session.reset();
    assert_eq!(pak_byte(&session), Some(0));
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::Field
    );
    assert_eq!(pak_byte(&session), Some(1));
}

#[test]
fn a_rumble_pak_reports_the_guests_motor_and_stops_at_reset() {
    let guest = Guest::default().rumble_on().video().idle();
    let mut session = CartridgeSession::boot_with_accessory(
        guest.image(),
        None,
        LaunchHardware::default(),
        Some(Accessory::RumblePak),
    )
    .unwrap();
    assert_eq!(session.rumble(), Some(false));
    assert_eq!(session.controller_pak(), None);
    let snapshot = session.snapshot().unwrap();
    let field = |session: &mut CartridgeSession| session.run_field(ControllerState::default());
    assert_eq!(field(&mut session), CartridgeField::Field);
    assert_eq!(session.rumble(), Some(true));
    session.restore(&snapshot).unwrap();
    assert_eq!(session.rumble(), Some(false));
    assert_eq!(field(&mut session), CartridgeField::Field);
    assert_eq!(session.rumble(), Some(true));

    // A reset keeps the Rumble Pak with its motor stopped.
    session.reset();
    assert_eq!(session.rumble(), Some(false));
    assert_eq!(field(&mut session), CartridgeField::Field);
    assert_eq!(session.rumble(), Some(true));

    // Swapping accessories replaces it.
    session.reset_with_accessory(Some(Accessory::ControllerPak(Box::new(
        [0; CONTROLLER_PAK_BYTES],
    ))));
    assert_eq!(session.rumble(), None);
    assert!(session.controller_pak().is_some());
    session.reset_with_accessory(None);
    assert_eq!((session.rumble(), session.controller_pak()), (None, None));
    assert_eq!(field(&mut session), CartridgeField::Field);
    assert_eq!(session.rumble(), None);
}

#[test]
fn ports_2_to_4_keep_their_accessories_across_resets() {
    let guest = Guest::default().rumble_on_port(1).video().idle();
    let mut session = CartridgeSession::boot(guest.image(), None).unwrap();
    let mut contents = Box::new([0; CONTROLLER_PAK_BYTES]);
    contents[0x7fe0] = 0x5a;
    assert!(session.set_extra_accessory(1, Some(Accessory::RumblePak)));
    assert!(session.set_extra_accessory(3, Some(Accessory::ControllerPak(contents))));
    assert!(!session.set_extra_accessory(0, Some(Accessory::RumblePak)));
    assert!(!session.set_extra_accessory(4, Some(Accessory::RumblePak)));
    assert_eq!(session.extra_rumble(1), Some(false));
    assert_eq!(session.extra_rumble(2), None);
    assert_eq!(session.extra_controller_pak(3).unwrap()[0x7fe0], 0x5a);
    assert_eq!((session.rumble(), session.controller_pak()), (None, None));
    let pad = Some(ControllerState::default());
    let field = |session: &mut CartridgeSession| {
        session.run_field_with_controllers(ControllerState::default(), [pad, None, None])
    };
    // The guest starts the motor of port 2's Rumble Pak.
    assert_eq!(field(&mut session), CartridgeField::Field);
    assert_eq!(session.extra_rumble(1), Some(true));
    assert_eq!(session.rumble(), None);
    let running = session.machine().state_digest();

    // A reset keeps every accessory, the motor stopped and the Pak's bytes.
    session.reset();
    assert_eq!(session.extra_rumble(1), Some(false));
    assert_eq!(session.extra_controller_pak(3).unwrap()[0x7fe0], 0x5a);
    assert_eq!(field(&mut session), CartridgeField::Field);
    assert_eq!(session.extra_rumble(1), Some(true));
    assert_eq!(session.machine().state_digest(), running);
    // So does changing port 1's accessory.
    session.reset_with_accessory(Some(Accessory::RumblePak));
    assert_eq!(session.rumble(), Some(false));
    assert_eq!(session.extra_rumble(1), Some(false));
    assert!(session.extra_controller_pak(3).is_some());

    // Removing port 4's Pak empties its slot.
    assert!(session.set_extra_accessory(3, None));
    assert_eq!(session.extra_controller_pak(3), None);
    // Without a controller in port 2 its Rumble Pak stays but is unreached.
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::Field
    );
    assert_eq!(session.extra_rumble(1), Some(false));
}

#[test]
fn snapshot_keeps_each_extra_controller_paks_contents() {
    let guest = Guest::default().video().idle();
    let pak = |byte| Box::new([byte; CONTROLLER_PAK_BYTES]);
    let mut session = CartridgeSession::boot_with_controller_pak(
        guest.image(),
        None,
        LaunchHardware::default(),
        pak(0x10),
    )
    .unwrap();
    let contents = [pak(0x21), pak(0x32), pak(0x43)];
    for (index, bytes) in contents.iter().enumerate() {
        assert!(
            session.set_extra_accessory(index + 1, Some(Accessory::ControllerPak(bytes.clone())))
        );
    }
    let snapshot = session.snapshot().unwrap();

    let replacement = pak(0x54);
    assert!(session.set_extra_accessory(1, Some(Accessory::ControllerPak(replacement.clone()))));
    assert!(session.set_extra_accessory(2, None));
    assert!(session.set_extra_accessory(3, Some(Accessory::RumblePak)));
    let later_snapshot = session.snapshot().unwrap();

    for (index, bytes) in contents.iter().enumerate() {
        assert_eq!(
            snapshot.extra_controller_pak(index + 1),
            Some(bytes.as_ref())
        );
    }
    assert_eq!(snapshot.extra_controller_pak(0), None);
    assert_eq!(snapshot.extra_controller_pak(4), None);
    assert_eq!(
        later_snapshot.extra_controller_pak(1),
        Some(replacement.as_ref())
    );
    assert_eq!(later_snapshot.extra_controller_pak(2), None);
    assert_eq!(later_snapshot.extra_controller_pak(3), None);
}

/// An MBC5 Game Boy cartridge with 32 KiB of ROM and 8 KiB of
/// battery-backed RAM holding `fill`.
fn game_boy(fill: u8) -> GameBoyCartridge {
    let mut rom = vec![0; 0x8000];
    rom[0x147] = 0x1b; // MBC5+RAM+BATTERY
    rom[0x149] = 0x02; // 8 KiB
    GameBoyCartridge::new(rom.into(), Some(vec![fill; 0x2000].into())).unwrap()
}

fn game_boy_fill(cartridge: Option<Option<&GameBoyCartridge>>) -> Option<Option<u8>> {
    cartridge.map(|cartridge| cartridge.map(|cartridge| cartridge.save().unwrap()[0]))
}

#[test]
fn transfer_paks_and_their_cartridges_stay_across_resets() {
    let guest = Guest::default().video().idle();
    let mut session = CartridgeSession::boot_with_accessory(
        guest.image(),
        None,
        LaunchHardware::default(),
        Some(Accessory::TransferPak(Some(game_boy(0x11)))),
    )
    .unwrap();
    assert!(session.set_extra_accessory(2, Some(Accessory::TransferPak(None))));
    assert!(session.set_extra_accessory(3, Some(Accessory::TransferPak(Some(game_boy(0x44))))));
    assert_eq!(game_boy_fill(session.transfer_pak()), Some(Some(0x11)));
    assert_eq!(game_boy_fill(session.extra_transfer_pak(1)), None);
    assert_eq!(game_boy_fill(session.extra_transfer_pak(2)), Some(None));
    assert_eq!(
        game_boy_fill(session.extra_transfer_pak(3)),
        Some(Some(0x44))
    );
    assert_eq!((session.rumble(), session.controller_pak()), (None, None));
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::Field
    );
    let digest = |session: &CartridgeSession| session.machine().state_digest();
    let snapshot = session.snapshot().unwrap();
    let before = digest(&session);

    // A reset keeps every Transfer Pak and Game Boy cartridge.
    session.reset();
    assert_eq!(game_boy_fill(session.transfer_pak()), Some(Some(0x11)));
    assert_eq!(game_boy_fill(session.extra_transfer_pak(2)), Some(None));
    assert_eq!(
        game_boy_fill(session.extra_transfer_pak(3)),
        Some(Some(0x44))
    );
    session.restore(&snapshot).unwrap();
    assert_eq!(digest(&session), before);

    // Port 1 can change to another cartridge or to no accessory.
    session.reset_with_accessory(Some(Accessory::TransferPak(Some(game_boy(0x22)))));
    assert_eq!(game_boy_fill(session.transfer_pak()), Some(Some(0x22)));
    session.reset_with_accessory(None);
    assert_eq!(session.transfer_pak(), None);
    assert_eq!(
        game_boy_fill(session.extra_transfer_pak(3)),
        Some(Some(0x44))
    );
}

#[test]
fn a_reset_keeps_the_time_a_game_boy_timer_counted() {
    let mut rom = vec![0; 0x8000];
    rom[0x147] = 0x0f; // MBC3+TIMER+BATTERY
    let timer = GameBoyCartridge::new(rom.into(), None).unwrap();
    let guest = Guest::default().video().idle();
    let mut session = CartridgeSession::boot_with_accessory(
        guest.image(),
        None,
        LaunchHardware::default(),
        Some(Accessory::TransferPak(Some(timer))),
    )
    .unwrap();
    for _ in 0..3 {
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
    }
    let now = |session: &CartridgeSession| session.machine().observe_cpu().time;
    let clock = |session: &CartridgeSession| {
        session
            .transfer_pak()
            .unwrap()
            .unwrap()
            .clock_at(now(session))
            .unwrap()
    };
    let counted = clock(&session);
    assert!(counted.subsecond_ticks > 0);
    session.reset();
    assert_eq!(clock(&session), counted);
}

#[test]
fn a_reset_keeps_the_time_a_cartridge_clock_counted() {
    let mut guest = Guest::default().video().idle();
    guest.save_code = Some(0x01); // ED header: no save, Joybus clock
    let mut session = guest.boot();
    assert_eq!(Guest::default().boot().machine().cartridge_clock(), None);
    for _ in 0..3 {
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
    }
    let counted = session.machine().cartridge_clock().unwrap();
    assert!(counted.subsecond_ticks > 0);
    session.reset();
    assert_eq!(session.machine().cartridge_clock(), Some(counted));

    // A new session using only the recorded boot must continue like reset.
    use pinch64_host::script::{Script, Start};
    let start = Start::Boot {
        expansion_pak: session.hardware().expansion_pak,
        console: session.hardware().console,
        eeprom_mode: session.hardware().eeprom_mode,
        save: None,
        clock: session.cartridge_clock().map(Box::new),
        pak: None,
        ports: Default::default(),
    };
    let script = Script::parse(&start.to_string()).unwrap();
    let mut replay = guest.boot();
    assert!(replay.set_cartridge_clock(script.start().unwrap().boot_clock().unwrap()));
    assert_eq!(replay.cartridge_clock(), Some(counted));
    for run in [&mut session, &mut replay] {
        assert_eq!(
            run.run_field(ControllerState::default()),
            CartridgeField::Field
        );
    }
    assert_eq!(
        session.machine().state_digest(),
        replay.machine().state_digest()
    );
}

#[test]
fn a_session_mounts_and_writes_its_cartridge_clock_file() {
    let mut guest = Guest::default().video().idle();
    guest.save_code = Some(0x01); // ED header: no save, Joybus clock
    let mut session = guest.boot();
    assert_eq!(Guest::default().boot().cartridge_clock_file(7), None);
    // 2026-12-13T15:04:05Z, then a day, hour, minute and second later.
    let mut bytes = [0; pinch64_host::cartridge_clock::CLOCK_FILE_BYTES];
    bytes[16..24].copy_from_slice(&[0x05, 0x04, 0x95, 0x13, 0x00, 0x12, 0x26, 0x01]);
    bytes[24..].copy_from_slice(&1_797_174_245u64.to_be_bytes());
    let now = pinch64_host::cartridge_clock::WallClock {
        unix_seconds: 1_797_174_245 + 90_061,
        utc_offset_seconds: 0,
    };
    let clock = pinch64_host::cartridge_clock::mount(Some(&bytes), Some(now)).unwrap();
    assert!(session.set_cartridge_clock(clock));
    let written = session.cartridge_clock_file(now.written_at()).unwrap();
    assert_eq!(
        written[16..24],
        [0x06, 0x05, 0x96, 0x14, 0x01, 0x12, 0x26, 0x01]
    );
    assert_eq!(written[24..], now.written_at().to_be_bytes());
}

/// Timer and VI interrupt counts the idle-loop handler keeps.
const TIMER_COUNT: u32 = 0xa94;
const VI_COUNT: u32 = 0xa98;

/// A guest that idles with timer and VI line interrupts enabled. The
/// handler counts each kind, re-arms Compare and acknowledges the VI.
/// `delay_slot` is the idle branch's delay-slot word. With `mapped`, it
/// idles at the KUSEG alias of the branch through a cached TLB entry that
/// maps virtual 0..32 KiB onto physical 0..32 KiB, as GoldenEye idles in
/// TLB-mapped code.
fn interrupting_idle_guest(delay_slot: u32, mapped: bool) -> Guest {
    interrupting_idle_guest_with_rsp(delay_slot, mapped, false)
}

/// An RSP loop of local scalar, DMEM and vector instructions that never
/// halts, so the RSP runs through every CPU stall and idle window. Its COP0
/// read stops each local projection, so windows also end early and resume
/// tick by tick.
const LOCAL_RSP_LOOP: [u32; 7] = [
    0x400b_2000, // mfc0 t3, SP_STATUS
    0x2508_0001, // addiu t0, t0, 1
    0xac08_0000, // sw t0, 0(zero)
    0x8c09_0004, // lw t1, 4(zero)
    0x4a02_0850, // vadd $v1, $v1, $v2
    0x0800_0000, // j 0
    0x0128_5021, // addu t2, t1, t0
];

fn interrupting_idle_guest_with_rsp(delay_slot: u32, mapped: bool, rsp: bool) -> Guest {
    Guest::default()
        .video()
        .tap(|code| code.extend(store(0x0c, 2))) // VI_V_INTR at line 2
        .handler(&[
            0x401b_6800,               // mfc0 k1, Cause
            0x337b_8000,               // andi k1, k1, IP7 (timer)
            0x1360_0009,               // beqz k1, vi
            0,                         //
            0x401b_5800,               // mfc0 k1, Compare
            0x277b_4000,               // addiu k1, k1, 0x4000
            0x409b_5800,               // mtc0 k1, Compare
            0x3c1a_a000,               // lui k0, uncached RDRAM
            0x8f5b_0000 | TIMER_COUNT, // lw k1, timer count
            0x277b_0001,               // addiu k1, k1, 1
            0xaf5b_0000 | TIMER_COUNT, // sw k1, timer count
            0x4200_0018,               // eret
            0x3c1a_a440,               // vi: lui k0, VI
            0xaf40_0010,               // sw zero, VI_CURRENT acknowledges
            0x3c1a_a000,               // lui k0, uncached RDRAM
            0x8f5b_0000 | VI_COUNT,    // lw k1, VI count
            0x277b_0001,               // addiu k1, k1, 1
            0xaf5b_0000 | VI_COUNT,    // sw k1, VI count
            0x4200_0018,               // eret
        ])
        .tap(|code| {
            if rsp {
                code.push(0x3c08_a400); // lui t0, SP DMEM; IMEM at 0x1000
                for (index, word) in LOCAL_RSP_LOOP.into_iter().enumerate() {
                    code.extend(store(0x1000 + 4 * index as u32, word));
                }
                code.extend([
                    0x3c08_a408, // lui t0, SP PC
                    0xad00_0000, // sw zero, SP_PC
                    0x3c08_a404, // lui t0, SP registers
                    0x3409_0005, // ori t1, zero, CLR_HALT | CLR_BROKE
                    0xad09_0010, // sw t1, SP_STATUS
                ]);
            }
            code.push(0x3c08_a430); // lui t0, MI
            code.extend(store(0x0c, 0x80)); // MI_MASK sets the VI bit
            code.extend([
                0x4009_4800, // mfc0 t1, Count
                0x2529_4000, // addiu t1, t1, 0x4000
                0x4089_5800, // mtc0 t1, Compare
                0x3409_8401, // ori t1, zero, IE | IM2 | IM7
                0x4089_6000, // mtc0 t1, Status
            ]);
            if mapped {
                code.extend([
                    0x4080_0000, // mtc0 zero, Index
                    0x4080_5000, // mtc0 zero, EntryHi: VPN2 0, ASID 0
                    0x3409_6000, // ori t1, zero, 16 KiB pages
                    0x4089_2800, // mtc0 t1, PageMask
                    0x3409_001f, // ori t1, zero, PFN 0, cached, D, V, G
                    0x4089_1000, // mtc0 t1, EntryLo0
                    0x3409_011f, // ori t1, zero, PFN 4, cached, D, V, G
                    0x4089_1800, // mtc0 t1, EntryLo1
                    0x4200_0002, // tlbwi
                    0x0411_0001, // bal next: ra = next
                    0,           //
                    0x3c0a_1fff, // next: lui t2, 0x1fff
                    0x354a_ffff, // ori t2, t2, 0xffff
                    0x03ea_f824, // and ra, ra, t2: the KUSEG alias
                    0x27ff_0018, // addiu ra, ra, 24: the idle branch
                    0x03e0_0008, // jr ra
                    0,           //
                ]);
            }
            code.extend([
                0x1000_ffff, // beq zero, zero, self
                delay_slot,
            ]);
        })
}

#[test]
fn skipped_idle_loops_match_an_unskippable_equivalent() {
    for mapped in [false, true] {
        idle_loops_match_an_unskippable_equivalent(mapped);
    }
}

fn idle_loops_match_an_unskippable_equivalent(mapped: bool) {
    // `or zero, zero, zero` behaves as `nop` but is not the idle pattern the
    // reference skips, so this pair compares skipping against stepping.
    let mut skipped = interrupting_idle_guest(0, mapped).boot();
    let mut stepped = interrupting_idle_guest(0x0000_0025, mapped).boot();
    for _ in 0..5 {
        assert_eq!(
            skipped.run_field(ControllerState::default()),
            stepped.run_field(ControllerState::default())
        );
        let (a, b) = (skipped.machine(), stepped.machine());
        assert_eq!(a.observe_cpu(), b.observe_cpu());
        for counter in [TIMER_COUNT, VI_COUNT] {
            assert_eq!(
                a.observe_word(PhysicalAddress(counter)),
                b.observe_word(PhysicalAddress(counter))
            );
        }
    }
    let counts = [TIMER_COUNT, VI_COUNT]
        .map(|counter| skipped.machine().observe_word(PhysicalAddress(counter)));
    // About 24 timer interrupts and one VI interrupt per field.
    assert!(counts[0] > Some(100) && counts[1] >= Some(4), "{counts:?}");
    // The loop runs at the requested alias.
    let pc = skipped.machine().observe_cpu().pc.0;
    assert_eq!(pc < 0x8000_0000, mapped, "{pc:#x}");
    // Most of each field idles, and only the `nop` loop is skipped.
    assert!(skipped.machine().idle_ticks_skipped() > 5 * 1_000_000);
    assert_eq!(stepped.machine().idle_ticks_skipped(), 0);
}

/// `lw t2, MI_MASK(t0)`: an uncached load in the idle branch's delay slot
/// owes stall ticks on every iteration, and keeps the loop unskippable.
const UNCACHED_LOAD_DELAY_SLOT: u32 = 0x8d0a_000c;

#[test]
fn skipped_idle_loops_match_the_stepping_ir_engine_at_every_boundary() {
    for mapped in [false, true] {
        skips_match_the_stepping_ir_engine(0, mapped);
    }
}

#[test]
fn skipped_stall_ticks_match_the_stepping_ir_engine_at_every_boundary() {
    for mapped in [false, true] {
        skips_match_the_stepping_ir_engine(UNCACHED_LOAD_DELAY_SLOT, mapped);
    }
}

#[test]
fn stall_ticks_with_a_running_rsp_match_the_stepping_ir_engine_at_every_boundary() {
    skips_match_the_stepping_ir_engine_with(UNCACHED_LOAD_DELAY_SLOT, false, true);
}

fn skips_match_the_stepping_ir_engine(slot_word: u32, mapped: bool) {
    skips_match_the_stepping_ir_engine_with(slot_word, mapped, false);
}

fn skips_match_the_stepping_ir_engine_with(slot_word: u32, mapped: bool, rsp: bool) {
    // The integer IR engine never skips idle loops or stall ticks, so from
    // one snapshot it is a full-state oracle for the reference's skips.
    // Requests end at short budgets, events and a stop on the delay slot,
    // and a long chain of requests crosses timer and VI interrupts. The
    // chain starts at the boot handoff, before any skip has run, so a skip
    // that loses an event diverges from the oracle instead of starting it
    // from an already wrong state.
    let mut session = interrupting_idle_guest_with_rsp(slot_word, mapped, rsp).boot();
    let handoff = session.machine().snapshot();
    session.run_field(ControllerState::default());
    let snapshot = session.machine().snapshot();
    let mut reference = Machine::new(VirtualAddress(0));
    let mut ir = Machine::new(VirtualAddress(0));
    reference.restore(&handoff);
    ir.restore(&handoff);
    // The field can end at either word of the idle loop.
    let cpu = session.machine().observe_cpu();
    let pc = if let Some(slot) = cpu.delay_slot {
        assert_eq!(cpu.pc.0, slot.branch_pc.0 + 4);
        assert_eq!(slot.resume_pc, slot.branch_pc);
        slot.branch_pc
    } else {
        cpu.pc
    };
    let request = |budget: u64, stop_at: Option<VirtualAddress>, event_in: Option<u64>| {
        move |now: u64| RunRequest {
            instruction_budget: budget,
            stop_at,
            event_at: event_in.map(|offset| GuestTime::from_ticks(now + offset)),
        }
    };
    let mut requests = Vec::new();
    for budget in (1..=12).chain([5_000, 70_001, 200_000]) {
        requests.push(request(budget, None, None));
    }
    for offset in (1..=12).chain([4_097, 65_536]) {
        requests.push(request(u64::MAX, None, Some(offset)));
    }
    requests.extend((0..200).map(|_| request(7_777, None, None)));
    for (index, make) in requests.into_iter().enumerate() {
        let now = reference.observe_cpu().time.ticks();
        assert_eq!(now, ir.observe_cpu().time.ticks(), "request {index}");
        let skipped = reference.run(make(now));
        let stepped = ir.run_integer_ir(make(now)).run;
        assert_eq!(skipped, stepped, "request {index}");
        assert_eq!(
            reference.state_digest(),
            ir.state_digest(),
            "request {index}"
        );
    }
    let skipped = if slot_word == 0 {
        reference.idle_ticks_skipped()
    } else {
        assert_eq!(reference.idle_ticks_skipped(), 0);
        reference.stall_ticks_skipped()
    };
    assert!(skipped > 1_000_000, "{skipped}");
    assert_eq!(ir.idle_ticks_skipped() + ir.stall_ticks_skipped(), 0);

    // A stop on the delay slot ends the request there from either word.
    // (The skip also refuses a window with a stop on its delay slot. Each
    // request clears the idle hint, so the delay-slot boundary of the same
    // request is checked first and that guard stays defensive.)
    let branch = PhysicalAddress((pc.0 & 0x1fff_ffff) as u32);
    assert_eq!(snapshot_word(&snapshot, branch), Some(0x1000_ffff));
    assert_eq!(
        snapshot_word(&snapshot, PhysicalAddress(branch.0 + 4)),
        Some(slot_word)
    );
    let delay_slot = VirtualAddress(pc.0.wrapping_add(4));
    for lead in 3..=8 {
        reference.restore(&snapshot);
        ir.restore(&snapshot);
        let bounds = request(lead, None, None)(0);
        assert_eq!(reference.run(bounds), ir.run_integer_ir(bounds).run);
        let stop = request(1_000_000, Some(delay_slot), None)(0);
        let skipped = reference.run(stop);
        assert_eq!(skipped, ir.run_integer_ir(stop).run, "lead {lead}");
        assert_eq!(skipped.exit, ExecutionExit::ReachedPc, "lead {lead}");
        assert_eq!(reference.state_digest(), ir.state_digest(), "lead {lead}");
    }
}

fn snapshot_word(snapshot: &pinch64_core::Snapshot, address: PhysicalAddress) -> Option<u32> {
    let mut machine = Machine::new(VirtualAddress(0));
    machine.restore(snapshot);
    machine.observe_word(address)
}

/// Unlock a SummerCart64, read SD sector 1 into its buffer, add one to the
/// sector's first word and write it back, following libcart's `sc_*` driver.
fn count_on_sd_card(code: &mut Vec<u32>) {
    let wait = |code: &mut Vec<u32>, offset: u32| code.push(0x8d00_0000 | offset); // lw zero, offset(t0)
    let command = |code: &mut Vec<u32>, writes: &[(u32, u32)]| {
        for &(offset, value) in writes {
            code.extend(store(offset, value));
            wait(code, offset);
        }
    };
    code.push(0x3c08_bfff); // lui t0, SummerCart64 registers
    command(code, &[(0x10, 0x5f55_4e4c), (0x10, 0x4f43_4b5f)]);
    command(code, &[(0x08, 1), (0x00, u32::from(b'i'))]);
    command(code, &[(0x04, 1), (0x00, u32::from(b'I'))]);
    command(
        code,
        &[(0x04, 0x1ffe_0000), (0x08, 1), (0x00, u32::from(b's'))],
    );
    code.extend([
        0x3c0a_bffe, // lui t2, SummerCart64 data buffer
        0x8d49_0000, // lw t1, 0(t2)
        0x2529_0001, // addiu t1, t1, 1
        0xad49_0000, // sw t1, 0(t2)
        0x8d40_0000, // lw zero, 0(t2)
    ]);
    command(code, &[(0x04, 1), (0x00, u32::from(b'I'))]);
    command(
        code,
        &[(0x04, 0x1ffe_0000), (0x08, 1), (0x00, u32::from(b'S'))],
    );
}

fn sector_count(session: &CartridgeSession) -> Option<u32> {
    session
        .machine()
        .sd_card_written_sectors()
        .find(|&(sector, _)| sector == 1)
        .map(|(_, bytes)| u32::from_be_bytes(bytes[..4].try_into().unwrap()))
}

#[test]
fn the_sd_card_keeps_guest_writes_across_a_reset() {
    let guest = Guest::default().tap(count_on_sd_card).video().idle();
    let card = || pinch64_host::SdCardImage::new(std::sync::Arc::from(vec![0; 4 * 512])).unwrap();
    let mut session = guest.boot();
    session.attach_sd_card(Some(card())).unwrap();
    session.run_field(ControllerState::default());
    assert_eq!(sector_count(&session), Some(1));
    let snapshot = session.snapshot().unwrap();
    let bytes = snapshot.to_bytes();

    // A reset is a power cycle: the board starts again, the card's contents stay.
    session.reset();
    assert_eq!(session_ticks(&session), 0);
    assert_eq!(sector_count(&session), Some(1));
    session.run_field(ControllerState::default());
    assert_eq!(sector_count(&session), Some(2));

    // A state restores the card contents it was taken with.
    session.restore(&snapshot).unwrap();
    assert_eq!(sector_count(&session), Some(1));

    // An encoded state needs a session with the same card image.
    let mut same = guest.boot();
    same.attach_sd_card(Some(card())).unwrap();
    let decoded = CartridgeSnapshot::from_bytes(&bytes, &same).unwrap();
    same.restore_owned(decoded).unwrap();
    assert_eq!(
        same.machine().state_digest(),
        session.machine().state_digest()
    );
    assert!(CartridgeSnapshot::from_bytes(&bytes, &guest.boot()).is_err());

    // In memory too, a state needs the same board and card image.
    let other_card =
        pinch64_host::SdCardImage::new(std::sync::Arc::from(vec![1; 4 * 512])).unwrap();
    let mut other = guest.boot();
    other.attach_sd_card(Some(other_card)).unwrap();
    let mut empty_slot = guest.boot();
    empty_slot.attach_sd_card(None).unwrap();
    for mut target in [other, empty_slot, guest.boot()] {
        let before = target.machine().state_digest();
        assert_eq!(target.restore(&snapshot), Err(RestoreError::OtherHardware));
        assert_eq!(target.machine().state_digest(), before);
    }

    let boardless = guest.boot().snapshot().unwrap();
    let mut with_card = guest.boot();
    with_card.attach_sd_card(Some(card())).unwrap();
    assert_eq!(
        with_card.restore(&boardless),
        Err(RestoreError::OtherHardware)
    );

    // Attaching is a launch choice, and a session takes one board, also
    // after a reset carried it.
    assert!(session.attach_sd_card(None).is_err());
    session.reset();
    assert_eq!(
        session.attach_sd_card(Some(card())),
        Err(pinch64_host::Sc64AttachError::AlreadyAttached)
    );
    assert_eq!(sector_count(&session), Some(1));
}

/// The host's choice of engine outlives a reset and a restore, which can bring
/// the state of the other engine.
#[test]
fn the_choice_of_engine_survives_reset_and_restore() {
    use pinch64_core::Engine;
    let guest = Guest::default().video().tap(|code| {
        // Count in memory at 0x80300000.
        code.extend([
            0x3c08_8030, // lui t0, 0x8030
            0x8d09_0000, // loop: lw t1, 0(t0)
            0x2529_0001, // addiu t1, t1, 1
            0x1000_fffd, // b loop
            0xad09_0000, // sw t1, 0(t0)
        ]);
    });
    let run = |session: &mut CartridgeSession| {
        for _ in 0..3 {
            let field = session.run_field(ControllerState::default());
            assert_eq!(field, CartridgeField::Field);
        }
        session.engine()
    };
    let mut session = guest.boot();
    assert_eq!(run(&mut session), Engine::Exact);
    let exact = session.snapshot().unwrap().to_bytes();
    session.set_engine(Engine::Fast);
    assert_eq!(run(&mut session), Engine::Fast);
    let fast = session.snapshot().unwrap().to_bytes();
    session.reset();
    assert_eq!(session.engine(), Engine::Exact);
    assert_eq!(run(&mut session), Engine::Fast);

    let mut restore = |bytes: &[u8]| {
        let state = CartridgeSnapshot::from_bytes(bytes, &session).unwrap();
        session.restore_owned(state).unwrap();
        (session.engine(), run(&mut session))
    };
    assert_eq!(restore(&exact), (Engine::Exact, Engine::Fast));
    assert_eq!(restore(&fast), (Engine::Fast, Engine::Fast));
    session.set_engine(Engine::Exact);
    assert_eq!(run(&mut session), Engine::Exact);
}

#[test]
fn cheats_apply_only_while_the_game_has_the_vi_enabled() {
    // The guest enables the VI, spins for about four fields, turns the VI
    // off again and idles.
    let mut guest = Guest::default().video();
    guest.code.extend([
        0x3c0c_0020, // lui t4, 0x20: about 2.1 million iterations
        0x258c_ffff, // addiu t4, t4, -1
        0x1580_fffe, // bnez t4, back one
        0,
        0x3c08_a440, // lui t0, VI
        0xad00_0000, // VI_CTRL = 0: blank
    ]);
    let mut session = guest.idle().boot();
    let cheats = pinch64_host::cheats::Cheats::parse("80003000 0001", 4 << 20).unwrap();
    session.set_cheats(Some(cheats));
    let at_boot = session.snapshot().unwrap();
    // The boot code runs with the VI blank, so codes wait: nothing is
    // stored or even attempted (RDRAM is not mapped yet either).
    let waiting = pinch64_host::cheats::Applied::default();
    assert_eq!(session.apply_cheats(), waiting);
    let mut applied = Vec::new();
    let mut fields = Vec::new();
    for _ in 0..12 {
        fields.push(session.run_field(ControllerState::default()));
        applied.push(session.apply_cheats().stores);
    }
    // Codes apply after every request that leaves the VI enabled, and stop
    // once the game blanks it, when fields stop too.
    let enabled = applied.iter().take_while(|&&stores| stores == 1).count();
    assert!(enabled >= 2, "{applied:?}");
    assert!(
        applied[enabled..].iter().all(|&stores| stores == 0),
        "{applied:?}"
    );
    assert!(enabled < applied.len(), "{applied:?}");
    assert!(
        fields[..enabled]
            .iter()
            .all(|field| *field == CartridgeField::Field),
        "{fields:?}"
    );
    assert_eq!(fields.last(), Some(&CartridgeField::NoField));
    // A state saved at boot restores a blank VI: codes wait again.
    session.restore(&at_boot).unwrap();
    assert_eq!(session.apply_cheats(), waiting);
}

#[test]
fn boot_time_cheats_apply_once_per_boot_when_codes_start() {
    let parse = |text| pinch64_host::cheats::Cheats::parse(text, 4 << 20).unwrap();
    let mut session = Guest::default().video().idle().boot();
    let word = |session: &CartridgeSession| {
        let mut bytes = [0; 2];
        session
            .machine()
            .load_for_host(pinch64_core::PhysicalAddress(0x3000), &mut bytes)
            .unwrap();
        bytes
    };
    // The boot code still runs with the VI off: nothing is due yet, and a
    // state saved now has not started codes.
    session.set_cheats(Some(parse("F1003000 1234\n80003002 0001")));
    let waiting = pinch64_host::cheats::Applied::default();
    assert_eq!(session.apply_cheats(), waiting);
    let at_boot = session.snapshot().unwrap().to_bytes();
    assert_eq!(at_boot[32] & 2, 0);
    // The first boundary that finds the VI enabled makes the boot store
    // and the other code; later ones only the other code.
    let mut applied = Vec::new();
    for _ in 0..3 {
        session.run_field(ControllerState::default());
        applied.push(session.apply_cheats().stores);
    }
    assert_eq!(applied, [2, 1, 1]);
    assert_eq!(word(&session), [0x12, 0x34]);
    let started = session.snapshot().unwrap().to_bytes();
    assert_eq!(started[32], 0b11);
    // A state saved after the start keeps it started; one from boot
    // makes the boot store again when codes start. Both restore paths
    // carry it.
    session
        .restore(&CartridgeSnapshot::from_bytes(&started, &session).unwrap())
        .unwrap();
    assert_eq!(session.apply_cheats().stores, 1);
    session
        .restore_owned(CartridgeSnapshot::from_bytes(&at_boot, &session).unwrap())
        .unwrap();
    session.run_field(ControllerState::default());
    assert_eq!(session.apply_cheats().stores, 2);
    // A refused restore of a boot state leaves codes started.
    let refused = CartridgeSnapshot::from_bytes(&at_boot, &session).unwrap();
    session.set_cheats(Some(parse("F1003000 1234")));
    assert!(session.restore(&refused).is_err());
    session.set_cheats(Some(parse("F1003000 1234\n80003002 0001")));
    session.run_field(ControllerState::default());
    assert_eq!(session.apply_cheats().stores, 1);
    session
        .restore(&CartridgeSnapshot::from_bytes(&at_boot, &session).unwrap())
        .unwrap();
    session.run_field(ControllerState::default());
    assert_eq!(session.apply_cheats().stores, 2);
    // Boot codes set after the start wait for a reset, which starts a new
    // boot.
    session.set_cheats(Some(parse("F0003000 0099")));
    session.run_field(ControllerState::default());
    assert_eq!(session.apply_cheats(), waiting);
    session.reset();
    assert_eq!(session.apply_cheats(), waiting);
    session.run_field(ControllerState::default());
    assert_eq!(session.apply_cheats().stores, 1);
    assert_eq!(word(&session)[0], 0x99);
}

#[test]
fn button_cheats_store_only_while_the_host_holds_the_gameshark_button() {
    let parse = |text| pinch64_host::cheats::Cheats::parse(text, 4 << 20).unwrap();
    let mut session = Guest::default().video().idle().boot();
    let word = |session: &CartridgeSession| {
        let mut bytes = [0; 2];
        session
            .machine()
            .load_for_host(pinch64_core::PhysicalAddress(0x3000), &mut bytes)
            .unwrap();
        bytes
    };
    session.set_cheats(Some(parse("89003000 1234\n80003002 0001")));
    // Released, only the other code stores; held, both; released again,
    // the button code's value stays where it was stored.
    let mut applied = Vec::new();
    for held in [false, true, false] {
        session.run_field(ControllerState::default());
        session.set_gameshark_button(held);
        applied.push((session.apply_cheats().stores, word(&session)));
    }
    assert_eq!(applied, [(1, [0, 0]), (2, [0x12, 0x34]), (1, [0x12, 0x34])]);
}

#[test]
fn a_snapshot_restores_only_with_the_cheats_it_was_saved_with() {
    let parse = |text| pinch64_host::cheats::Cheats::parse(text, 4 << 20).unwrap();
    let mut session = Guest::default().video().idle().boot();
    // No cheats, and empty cheats, are the same identity.
    let plain = session.snapshot().unwrap().to_bytes();
    session.set_cheats(Some(parse("# none")));
    assert!(session.cheats().is_none());
    session
        .restore(&CartridgeSnapshot::from_bytes(&plain, &session).unwrap())
        .unwrap();

    session.set_cheats(Some(parse("80003000 0001\n")));
    let lives = session.snapshot().unwrap().to_bytes();
    // The digest of the active codes follows the cheats byte.
    assert_eq!(lives[32], 1);
    let expected: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(b"80003000 0001\n").into();
    assert_eq!(lives[33..65], expected);
    assert_eq!(lives.len(), plain.len() + 32);
    let digest = session.machine().state_digest();
    // Codes spelled another way are the same cheats.
    session.set_cheats(Some(parse("# lives\n80003000   0001")));
    session
        .restore(&CartridgeSnapshot::from_bytes(&lives, &session).unwrap())
        .unwrap();
    assert_eq!(session.machine().state_digest(), digest);

    // Other codes, more codes or no codes refuse both ways, before the
    // machine changes.
    for (active, saved_with, expected) in [
        (Some("80003000 0002"), &lives, (true, true)),
        (Some("80003000 0001\n80003002 0001"), &lives, (true, true)),
        (None, &lives, (true, false)),
        (Some("80003000 0001"), &plain, (false, true)),
    ] {
        session.set_cheats(active.map(parse));
        let state = CartridgeSnapshot::from_bytes(saved_with, &session).unwrap();
        let refusal = RestoreError::OtherCheats {
            saved_with: expected.0,
            active: expected.1,
        };
        assert_eq!(state.check_cheats(&session).err(), Some(refusal.clone()));
        session.run_field(ControllerState::default());
        let before = session.machine().state_digest();
        assert_eq!(session.restore(&state).err(), Some(refusal.clone()));
        assert_eq!(session.restore_owned(state).err(), Some(refusal));
        assert_eq!(session.machine().state_digest(), before);
    }
    assert_eq!(
        RestoreError::OtherCheats {
            saved_with: false,
            active: true
        }
        .to_string(),
        "the state was saved without cheats; turn every cheat off to load it"
    );

    // A damaged cheats byte is not a state.
    let mut damaged = lives.clone();
    damaged[32] = 2;
    assert_eq!(
        CartridgeSnapshot::from_bytes(&damaged, &session).err(),
        Some(RestoreError::State(SnapshotError::InvalidState))
    );
}

#[test]
fn a_mouse_stays_through_resets_unless_port_1_gets_a_pak() {
    let guest = Guest::default().video().idle();
    let mut session = guest.boot();
    // A refused mouse leaves port 1's controller and its Pak alone.
    session.reset_with_accessory(Some(Accessory::RumblePak));
    let before = session.machine().state_digest();
    assert!(!session.attach_mouse(0));
    assert_eq!(session.machine().state_digest(), before);
    session.reset_with_accessory(None);
    assert!(session.attach_mouse(0));
    assert_eq!(session.machine().mouse_port(), Some(0));
    session.reset_with_accessory(None);
    assert_eq!(session.machine().mouse_port(), Some(0));
    assert_eq!(
        session.run_field_with_ports([None; 4]),
        CartridgeField::Field
    );
    // A Pak for port 1 needs its controller back.
    session.reset_with_accessory(Some(Accessory::RumblePak));
    assert_eq!(session.machine().mouse_port(), None);
    assert!(session.rumble().is_some());
    // A mouse in another port stays.
    assert!(session.attach_mouse(2));
    session.reset_with_accessory(Some(Accessory::RumblePak));
    assert_eq!(session.machine().mouse_port(), Some(2));
}

#[test]
fn bio_sensors_stay_through_resets() {
    let guest = Guest::default().video().idle();
    let mut session = guest.boot();
    let sensor = |beats_per_minute| Some(Accessory::BioSensor { beats_per_minute });
    session.reset_with_accessory(sensor(64));
    assert!(session.set_extra_accessory(2, sensor(90)));
    assert_eq!(session.machine().bio_sensor(0), Some(64));
    assert_eq!(session.machine().bio_sensor(2), Some(90));
    assert_eq!(session.machine().bio_sensor(1), None);
    assert!(session.rumble().is_none());
    // A plain reset keeps both; another port-1 accessory replaces only it.
    session.reset();
    assert_eq!(session.machine().bio_sensor(0), Some(64));
    assert_eq!(session.machine().bio_sensor(2), Some(90));
    session.reset_with_accessory(Some(Accessory::RumblePak));
    assert_eq!(session.machine().bio_sensor(0), None);
    assert_eq!(session.machine().bio_sensor(2), Some(90));
}
