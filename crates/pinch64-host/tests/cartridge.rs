// SPDX-License-Identifier: GPL-3.0-or-later

//! Cartridge sessions boot authored guests through the core's production path,
//! libdragon's compatibility IPL3 (`pinch64-core/tests/fixtures`), and run them
//! one VI field at a time. The guests are hand-assembled MIPS; their Joybus
//! frames follow N64brew "Joybus Protocol" rev. 5942 and their VI values are
//! libdragon's `vi_ntsc_p` preset (`src/vi.h` at e356bf3f).

use pinch64_core::{
    Access, AudioBatch, CartridgeImageError, ControllerState, ExecutionExit, GuestTime,
    Ipl3BootError, Machine, PhysicalAddress, RunRequest, SoftwareException, VirtualAddress,
};
use pinch64_host::{
    Accessory, CARTRIDGE_FIELD_BUDGET, CONTROLLER_PAK_BYTES, CartridgeField, CartridgeLoadError,
    CartridgeSession, GameBoyCartridge, Halt, LaunchHardware, RestoreError,
};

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
        let top = self.code.len();
        self.code.extend([jal, 0x3404_0000 | POLL_FRAME]); // a0 = frame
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
    // Ceiling conversion from 48,681,818 Hz video clocks to 93.75 MHz ticks.
    let ticks = |clocks: u64| (clocks * 93_750_000).div_ceil(48_681_818);
    // The blank VI checks its control register every 0x800 clocks, so line 1
    // starts at such a check. Line 1 lasts H_SYNC_LEAP's 0xc15 clocks, later
    // lines H_SYNC + 1; V_VIDEO starts at half-line 37, so line 18 begins the
    // image, and a progressive field is 263 lines.
    const TO_IMAGE: u64 = 3093 + 16 * 3094;
    const FIELD: u64 = 3093 + 262 * 3094;
    let mut session = Guest::default().video().idle().boot();
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::Field
    );
    let first = session_ticks(&session);
    let start = (1..)
        .map(|check| check * 0x800 + TO_IMAGE)
        .find(|&clocks| ticks(clocks) >= first)
        .unwrap();
    assert_eq!(ticks(start), first);
    for field in 1..4 {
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
    let mut session = Guest::default().video().poll_four_controllers().boot();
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
    let digests: Vec<_> = (0..2)
        .map(|_| {
            assert_eq!(session.run_field(input), CartridgeField::Field);
            session.machine().state_digest()
        })
        .collect();
    session.restore(&snapshot).unwrap();
    for digest in digests {
        assert_eq!(session.run_field(input), CartridgeField::Field);
        assert_eq!(session.machine().state_digest(), digest);
    }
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
fn an_exception_that_never_retires_halts_the_session() {
    // The handler is itself a syscall, so each delivery re-enters it with
    // nothing retired and the machine state unchanged.
    let mut session = Guest::default()
        .video()
        .handler(&[SYSCALL])
        .tap(|code| code.push(SYSCALL))
        .idle()
        .boot();
    let stalled =
        CartridgeField::Halted(Halt::Stalled(ExecutionExit::SoftwareExceptionDelivered {
            exception: SoftwareException::Syscall,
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

    let other = Guest::default().video().idle().boot();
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
fn snapshots_restore_only_with_the_same_launch_hardware() {
    let image = expansion_and_viewer_guest().image();
    let expanded = LaunchHardware {
        expansion_pak: true,
        is_viewer: true,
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

        let mut session = guest.idle().boot();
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

    #[cfg(feature = "rdp-publication-probe")]
    #[test]
    fn pending_rsp_draw_can_reach_an_offset_load_or_stop_at_its_observer() {
        use pinch64_core::{
            RdpPublicationCpuStop, RdpPublicationMode, RdpPublicationProbe, RdpPublicationRspStop,
        };

        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Observer {
            Load,
            SecondDraw,
            SecondDrawDmaOtherPage,
            SecondDrawBlendsFirstColor,
            SecondDrawDmaSharedPage,
            SecondDrawDmaNextSource,
            DpcFetch,
            SyncFull,
            StartupStall,
            DisjointDma,
            DisjointDmaRead,
            OverlappingDma,
            OverlappingDmaRead,
        }

        const LOAD_LIST: u32 = RDP_LIST + 0x40;
        const SYNC_LIST: u32 = LOAD_LIST + 0x30;
        const DMA_VERIFY_LIST: u32 = LOAD_LIST + 0x80;
        const FILL_COLOR: u32 = 0xf801_07c0;
        const DMA_PATTERN: u32 = 0x1234_2461;
        const SECOND_FB: u32 = FB + 0x100;
        let draw = vec![
            0x3f10_001f,
            FB, // RGBA16 color image, width 32.
            0x3e00_0000,
            FB + 0x2000, // Separate aligned depth image.
            0x2d00_0000,
            0x0007_c008, // Scissor (0, 0) to (31, 2).
            0x2f30_0000,
            0, // FILL cycle.
            0x3700_0000,
            FILL_COLOR,
            0x3600_c000,
            0, // Fill inclusive pixels (0, 0) through (3, 0).
        ];
        let load = vec![
            0x2700_0000,
            0, // SyncPipe.
            0x3d10_001f,
            FB - 8, // Texture image begins outside the framebuffer.
            0x3510_0200,
            0, // RGBA16 tile 0, stride one word.
            0x3401_0000,
            0x0001_c000, // Load s=4..7 at t=0.
        ];

        for observer in [
            Observer::Load,
            Observer::SecondDraw,
            Observer::SecondDrawDmaOtherPage,
            Observer::SecondDrawBlendsFirstColor,
            Observer::SecondDrawDmaSharedPage,
            Observer::SecondDrawDmaNextSource,
            Observer::DpcFetch,
            Observer::SyncFull,
            Observer::StartupStall,
            Observer::DisjointDma,
            Observer::DisjointDmaRead,
            Observer::OverlappingDma,
            Observer::OverlappingDmaRead,
        ] {
            let blends_first_color = observer == Observer::SecondDrawBlendsFirstColor;
            let mut draw = draw.clone();
            if blends_first_color {
                draw[5] = 0x0007_c030; // Scissor (0, 0) to (31, 12).
                draw[10] = 0x3600_c01c; // Fill through (3, 7).
            }
            let second_fb = if observer == Observer::SecondDrawDmaNextSource {
                FB + 0x1000
            } else {
                SECOND_FB
            };
            let dma_address = match observer {
                Observer::DisjointDma | Observer::DisjointDmaRead => Some(FB + 0x100),
                Observer::OverlappingDma | Observer::OverlappingDmaRead => Some(FB),
                Observer::SecondDrawDmaOtherPage | Observer::SecondDrawBlendsFirstColor => {
                    Some(FB + 0x4000)
                }
                Observer::SecondDrawDmaSharedPage => Some(FB + 0x200),
                Observer::SecondDrawDmaNextSource => Some(second_fb + 8),
                _ => None,
            };
            let second_draw_with_dma = matches!(
                observer,
                Observer::SecondDrawDmaOtherPage
                    | Observer::SecondDrawBlendsFirstColor
                    | Observer::SecondDrawDmaSharedPage
                    | Observer::SecondDrawDmaNextSource
            );
            let following_draw = observer == Observer::SecondDraw || second_draw_with_dma;
            let dma_reads = matches!(
                observer,
                Observer::DisjointDmaRead | Observer::OverlappingDmaRead
            );
            let mode = if second_draw_with_dma {
                RdpPublicationMode::JoinDrawAcrossDisjointPages
            } else if following_draw {
                RdpPublicationMode::JoinDrawWithDisjointDma
            } else if dma_address.is_some() {
                RdpPublicationMode::JoinLoadWithDisjointDma
            } else {
                RdpPublicationMode::JoinLoad
            };
            let mut verify_dma_load = load.clone();
            let mut load = if blends_first_color {
                vec![
                    0x2700_0000,
                    0, // SyncPipe
                    0x2f00_00f0,
                    0xf550_4040, // 1-cycle, no dither, force blend fog with memory color.
                    0x3cff_ffff,
                    0xfffd_f6fb, // Combiner returns primitive color and alpha.
                    0x3a00_0000,
                    0x0000_00ff,
                    0x3800_0000,
                    0x00f8_0080, // Green fog at half alpha, with B = 1 - A.
                    0x3602_001c,
                    0x0000_0004, // Rectangle from (0, 1) to (8, 7).
                ]
            } else if following_draw {
                vec![
                    0x2700_0000,
                    0, // SyncPipe
                    0x3f10_001f,
                    second_fb, // RGBA16 on a second image
                    0x3700_0000,
                    DMA_PATTERN, // independent fill color
                    0x3600_c000,
                    0, // First four pixels of the second image
                ]
            } else {
                load.clone()
            };
            if let Some(address) = dma_address.filter(|_| !dma_reads) {
                if second_draw_with_dma {
                    verify_dma_load[3] = address - 8;
                } else {
                    load[3] = address - 8;
                }
            }
            let mut rsp = Vec::new();
            if observer != Observer::StartupStall {
                // Let the CPU pay its startup stalls and warm the register loop.
                rsp.extend([
                    0x2403_0020, // addiu r3, zero, 32
                    0x2463_ffff, // loop: addiu r3, r3, -1
                    0x1460_fffe, // bne r3, zero, loop
                    0,
                ]);
            }
            let move_to_dpc = |rsp: &mut Vec<u32>, value: u32, mtc0: u32| {
                rsp.extend([
                    0x3c01_0000 | value >> 16,
                    0x3421_0000 | (value & 0xffff),
                    mtc0,
                ]);
            };
            move_to_dpc(&mut rsp, RDP_LIST, 0x4081_4000); // DPC_START
            move_to_dpc(&mut rsp, RDP_LIST + 4 * draw.len() as u32, 0x4081_4800); // DPC_END
            rsp.extend([
                0x4002_5800, // mfc0 r2, DPC_STATUS
                0xac02_0000, // sw r2, 0(zero): status observation in DMEM
                0x4004_5000, // mfc0 r4, DPC_CURRENT
                0xac04_0004, // sw r4, 4(zero): current observation in DMEM
            ]);
            match observer {
                Observer::Load | Observer::SecondDraw | Observer::StartupStall => {}
                Observer::DisjointDmaRead | Observer::OverlappingDmaRead => {
                    move_to_dpc(&mut rsp, 0x20, 0x4081_0000); // SP_MEM_ADDR
                    move_to_dpc(&mut rsp, dma_address.unwrap(), 0x4081_0800); // SP_DRAM_ADDR
                    rsp.push(0x4080_1000); // One 8-byte beat through SP_RD_LEN.
                }
                Observer::DisjointDma
                | Observer::OverlappingDma
                | Observer::SecondDrawDmaOtherPage
                | Observer::SecondDrawBlendsFirstColor
                | Observer::SecondDrawDmaSharedPage
                | Observer::SecondDrawDmaNextSource => {
                    move_to_dpc(&mut rsp, 0x20, 0x4081_0000); // SP_MEM_ADDR
                    move_to_dpc(&mut rsp, dma_address.unwrap(), 0x4081_0800); // SP_DRAM_ADDR
                    rsp.extend([
                        0x3c05_0000 | DMA_PATTERN >> 16,
                        0x34a5_0000 | DMA_PATTERN & 0xffff,
                        0xac05_0020, // sw r5, 0x20(zero)
                        0xac05_0024, // sw r5, 0x24(zero)
                        0x4080_1800, // One 8-byte beat through SP_WR_LEN.
                    ]);
                }
                Observer::DpcFetch => {
                    // The alternating fill words themselves form a SET_FOG_COLOR
                    // command, with the same value as its payload.
                    move_to_dpc(&mut rsp, FB, 0x4081_4000);
                    move_to_dpc(&mut rsp, FB + 8, 0x4081_4800);
                }
                Observer::SyncFull => {
                    move_to_dpc(&mut rsp, SYNC_LIST, 0x4081_4000);
                    move_to_dpc(&mut rsp, SYNC_LIST + 8, 0x4081_4800);
                }
            }
            move_to_dpc(&mut rsp, LOAD_LIST, 0x4081_4000);
            move_to_dpc(&mut rsp, LOAD_LIST + 8, 0x4081_4800); // SyncPipe only
            move_to_dpc(&mut rsp, LOAD_LIST + 4 * load.len() as u32, 0x4081_4800);
            if second_draw_with_dma {
                move_to_dpc(&mut rsp, DMA_VERIFY_LIST, 0x4081_4000);
                move_to_dpc(
                    &mut rsp,
                    DMA_VERIFY_LIST + 4 * verify_dma_load.len() as u32,
                    0x4081_4800,
                );
            }
            rsp.push(0x0000_000d); // break

            let mut guest = Guest::default().video();
            guest.code.push(0x3c08_a010); // Uncached framebuffer.
            for offset in [0xfff8, 0xfffc, 0, 4, 8, 12] {
                guest.code.extend(store(offset, 0x5a5a_5a5a));
            }
            if blends_first_color {
                guest.code.extend(store(4 * 64 + 4, 0x0001_0001)); // Black before either draw.
                guest.code.extend(store(4 * 64 + 12, 0x0001_0001)); // Black outside the fill.
                guest.code.extend(store(4 * 64 + 20, 0x003f_003f)); // Blue outside both draws.
            }
            if observer == Observer::DisjointDmaRead {
                for offset in [0x100, 0x104] {
                    guest.code.extend(store(offset, DMA_PATTERN));
                }
            }
            guest.code.push(0x3c08_a400); // SP IMEM is at offset 0x1000.
            for (index, word) in rsp.iter().enumerate() {
                guest.code.extend(store(0x1000 + 4 * index as u32, *word));
            }
            guest.code.extend([
                0x3c0f_8010, // t7 = cached framebuffer
                0x8df8_0000, // Warm the cache line with the RAM sentinel.
                0x240e_0000, // t6 = count of executed likely slots.
            ]);
            let cpu_loop = SEGMENT / 4 + guest.code.len() as u32 + 6;
            guest.code.extend([
                0x3c08_a408,            // t0 = SP_PC
                0xad00_0000,            // sw zero, 0(t0)
                0x3c08_a404,            // t0 = SP_STATUS block
                0x240a_0080,            // t2 = 128
                0x3409_0005,            // t1 = CLR_HALT | CLR_BROKE
                0xad09_0010,            // Release the CPU-clocked RSP.
                0x254a_ffff,            // addiu t2, t2, -1
                0x5140_0005,            // beql t2, zero, done
                0x25ce_0001,            // Increment t6 only if the branch is taken.
                0x8df8_0000,            // Load the old cached framebuffer word.
                0xade9_0008,            // Write the same cache line, with no writeback.
                0x0800_0000 | cpu_loop, // j loop
                0,                      // nop (slot)
                0x8df9_0008,            // Read the dirty cache word after publication.
                0x3c08_a400,            // t0 = DMEM
                0x8d0b_0000,            // lw t3, 0(t0): observed DPC_STATUS
                0x8d0c_0004,            // lw t4, 4(t0): observed DPC_CURRENT
                0x8d12_0020,            // lw s2, 0x20(t0): DMA destination in DMEM
                0x3c08_a430,            // t0 = MI
                0x8d0d_0008,            // lw t5, 8(t0): MI_INTR
            ]);
            let stop = VirtualAddress(
                0xffff_ffff_8000_0000 | u64::from(SEGMENT + 4 * guest.code.len() as u32),
            );
            guest.data.push((RDP_LIST, draw.clone()));
            guest.data.push((LOAD_LIST, load.clone()));
            guest.data.push((SYNC_LIST, vec![0x2900_0000, 0])); // SyncFull.
            if second_draw_with_dma {
                guest.data.push((DMA_VERIFY_LIST, verify_dma_load));
            }
            let guest = guest.idle();

            let mut observations = Vec::new();
            for experimental in [false, true] {
                let mut session = guest.boot();
                let renderer = Renderer::new().unwrap();
                eprintln!("paraLLEl-RDP device: {}", renderer.rdp().device());
                assert!(session.attach_renderer(renderer));
                let (run, probe) = session
                    .run_rdp_publication_case(
                        RunRequest {
                            stop_at: Some(stop),
                            instruction_budget: 2_000_000,
                            event_at: None,
                        },
                        experimental.then_some(mode),
                    )
                    .unwrap();
                assert_eq!(run.exit, ExecutionExit::ReachedPc);
                if experimental {
                    let admitted = match (observer, probe) {
                        (
                            Observer::Load | Observer::DisjointDmaRead,
                            Some(RdpPublicationProbe::Load(retired)),
                        )
                        | (
                            Observer::SecondDraw
                            | Observer::SecondDrawDmaOtherPage
                            | Observer::SecondDrawBlendsFirstColor,
                            Some(RdpPublicationProbe::Draw(retired)),
                        )
                        | (
                            Observer::SecondDrawDmaSharedPage | Observer::SecondDrawDmaNextSource,
                            Some(RdpPublicationProbe::BeforeRspEffect(
                                retired,
                                RdpPublicationRspStop::DpcCommand(0x36),
                            )),
                        )
                        | (
                            Observer::DpcFetch,
                            Some(RdpPublicationProbe::BeforeDpcFetch(retired)),
                        )
                        | (
                            Observer::SyncFull,
                            Some(RdpPublicationProbe::BeforeRspEffect(
                                retired,
                                RdpPublicationRspStop::DpcCommand(0x29),
                            )),
                        )
                        | (
                            Observer::DisjointDma,
                            Some(RdpPublicationProbe::BeforeRspEffect(
                                retired,
                                RdpPublicationRspStop::DpcCommand(0x34),
                            )),
                        )
                        | (
                            Observer::OverlappingDma | Observer::OverlappingDmaRead,
                            Some(RdpPublicationProbe::BeforeCpuOrDevice(
                                retired,
                                RdpPublicationCpuStop::DmaDrawOverlap,
                            )),
                        ) => retired,
                        (Observer::StartupStall, Some(RdpPublicationProbe::Load(0))) => 0,
                        _ => panic!("wrong publication path {probe:?} for {observer:?}"),
                    };
                    assert!(admitted > 0 || observer == Observer::StartupStall);
                    eprintln!("pending draw observation: {probe:?}, {observer:?}");
                }
                let machine = session.machine();
                let pixels = [0xf8, 0x01, 0x07, 0xc0, 0xf8, 0x01, 0x07, 0xc0];
                let dma_bytes = [0x12, 0x34, 0x24, 0x61, 0x12, 0x34, 0x24, 0x61];
                let mut color = [0x5a; 24];
                let framebuffer = if observer == Observer::OverlappingDma {
                    &dma_bytes
                } else {
                    &pixels
                };
                color[8..16].copy_from_slice(framebuffer);
                assert_eq!(
                    machine.observe_bytes(PhysicalAddress(FB - 8), 24),
                    Some(color.as_slice())
                );
                let mut hidden = [0; 4];
                assert!(machine.read_hidden_rdram_for_rdp(FB, &mut hidden));
                assert_eq!(
                    hidden,
                    if observer == Observer::OverlappingDma {
                        [0, 3, 0, 3]
                    } else {
                        [3, 0, 3, 0]
                    }
                );
                if let Some(address) =
                    dma_address.filter(|_| observer != Observer::OverlappingDmaRead)
                {
                    assert_eq!(
                        machine.observe_bytes(PhysicalAddress(address), 8),
                        Some(dma_bytes.as_slice()),
                    );
                    assert!(machine.read_hidden_rdram_for_rdp(address, &mut hidden));
                    assert_eq!(hidden, [0, 3, 0, 3]);
                }
                if dma_reads {
                    let word = if observer == Observer::OverlappingDmaRead {
                        FILL_COLOR
                    } else {
                        DMA_PATTERN
                    };
                    assert_eq!(
                        machine.observe_cpu().register(18),
                        Some(word as i32 as i64 as u64)
                    );
                }
                if blends_first_color {
                    let pixel = |x: u32| {
                        let bytes = machine
                            .observe_bytes(PhysicalAddress(FB + 4 * 64 + 2 * x), 2)
                            .unwrap();
                        u16::from_be_bytes(bytes.try_into().unwrap()) & !1
                    };
                    // See pinch64-rdp's blend_depth.rs for the manual formula
                    // and 5-bit weights. Each half-weight 31-range channel
                    // yields 15 with either formula. Ignore the coverage bit.
                    assert_eq!(pixel(2), (15 << 11) | (15 << 6), "red fill under green fog");
                    assert_eq!(pixel(6), 15 << 6, "black beside the fill under green fog");
                    assert_eq!(pixel(10), 0x003e, "blue guard outside both rectangles");
                } else if following_draw {
                    assert_eq!(
                        machine.observe_bytes(PhysicalAddress(second_fb), 8),
                        Some(dma_bytes.as_slice())
                    );
                    assert!(machine.read_hidden_rdram_for_rdp(second_fb, &mut hidden));
                    assert_eq!(hidden, [0, 3, 0, 3]);
                }
                let state = machine.rdp_state().unwrap();
                assert_eq!(
                    state.tmem[..8],
                    if dma_address.is_some() && !dma_reads {
                        dma_bytes
                    } else if following_draw {
                        [0; 8]
                    } else {
                        pixels
                    }
                );
                assert_eq!(
                    state.commands.contains(&[FILL_COLOR, FILL_COLOR]),
                    observer == Observer::DpcFetch
                );
                assert_eq!(machine.observe_cpu().register(11), Some(0xa8));
                assert_eq!(machine.observe_cpu().register(14), Some(1));
                assert_eq!(machine.observe_cpu().register(24), Some(0x5a5a_5a5a));
                assert_eq!(machine.observe_cpu().register(25), Some(5));
                assert_eq!(
                    machine.observe_cpu().register(12),
                    Some(u64::from(RDP_LIST) + 4 * draw.len() as u64)
                );
                assert_eq!(
                    machine.observe_cpu().register(13).unwrap() & 0x20 != 0,
                    observer == Observer::SyncFull
                );
                let at_stop = (run, machine.observe_cpu().time, machine.state_digest());
                // Resume through the ordinary cartridge field path after the
                // explicit request, with a clean, publishable machine.
                assert!(session.snapshot().is_some());
                assert_eq!(
                    session.run_field(ControllerState::default()),
                    CartridgeField::Field
                );
                let frame = session.frame().unwrap();
                observations.push((
                    at_stop,
                    session.machine().state_digest(),
                    frame.width,
                    frame.height,
                    frame.rgba.clone(),
                ));
            }
            assert_eq!(observations[0], observations[1]);
            let mut field_probe = guest.boot();
            assert!(field_probe.attach_renderer(Renderer::new().unwrap()));
            field_probe.enable_rdp_publication_probe(mode);
            assert_eq!(
                field_probe.run_field(ControllerState::default()),
                CartridgeField::Field
            );
            let stats = field_probe.finish_rdp_publication_probe();
            if observer == Observer::StartupStall {
                assert_eq!(stats.bursts_with_stall_ticks, 1);
                assert!(stats.stall_ticks > 0);
                assert_eq!(stats.combined_with_stall_ticks, 1);
                assert_eq!(stats.bursts.get(&RdpPublicationProbe::Load(0)), Some(&1));
            } else if dma_address.is_some() {
                assert_eq!(
                    stats.dma_read_beats,
                    u64::from(observer == Observer::DisjointDmaRead)
                );
                assert_eq!(
                    stats.dma_write_beats,
                    u64::from(observer == Observer::DisjointDma || second_draw_with_dma)
                );
                assert_eq!(
                    stats.joined_draws_after_dma,
                    u64::from(observer == Observer::SecondDrawDmaOtherPage || blends_first_color)
                );
                if observer == Observer::SecondDrawDmaNextSource {
                    assert_eq!(
                        stats
                            .draws_after_dma
                            .get(&pinch64_core::RdpDrawSourceObservation::OverlappingHull),
                        Some(&1)
                    );
                }
                if observer == Observer::DisjointDma {
                    assert_eq!(
                        stats
                            .tiles_after_dma
                            .get(&pinch64_core::RdpLoadTileSourceObservation::OverlappingHull),
                        Some(&1)
                    );
                }
            } else {
                let paths: Vec<_> = stats.bursts.keys().copied().collect();
                assert!(
                    matches!(
                        (observer, paths.as_slice()),
                        (Observer::Load, [RdpPublicationProbe::Load(_)])
                            | (Observer::SecondDraw, [RdpPublicationProbe::Draw(_)])
                            | (Observer::DpcFetch, [RdpPublicationProbe::BeforeDpcFetch(_)])
                            | (
                                Observer::SyncFull,
                                [RdpPublicationProbe::BeforeRspEffect(
                                    _,
                                    pinch64_core::RdpPublicationRspStop::DpcCommand(0x29)
                                )]
                            )
                    ),
                    "wrong ordinary field path {observer:?}, {stats:?}"
                );
                assert_eq!(stats.stall_ticks, 0);
            }
            eprintln!("ordinary field pending draw {observer:?}: {stats:?}");
            let (_, digest, width, height, rgba) = &observations[0];
            let scanout = field_probe.frame().unwrap();
            assert_eq!(field_probe.machine().state_digest(), *digest);
            assert_eq!((scanout.width, scanout.height), (*width, *height));
            assert!(scanout.rgba == *rgba);
        }
    }

    #[cfg(feature = "rdp-publication-probe")]
    #[test]
    #[ignore = "requires the pinned libdragon RDPQ Demo and an actual Vulkan backend"]
    fn public_rdpq_demo_one_pending_draw_matches_serial_fields() {
        use sha2::{Digest, Sha256};

        let hex = |bytes: &[u8]| {
            bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        };
        let rom = std::fs::read(std::env::var_os("PINCH64_PROBE_RDPQ_DEMO").unwrap()).unwrap();
        assert_eq!(
            hex(&Sha256::digest(&rom)),
            "51727e41a1440a0007776e702c7923a2f23d6496948f5e37c8d676aa98b08509"
        );
        let mut serial = CartridgeSession::boot(rom.clone(), None).unwrap();
        let mut experimental = CartridgeSession::boot(rom, None).unwrap();
        for session in [&mut serial, &mut experimental] {
            let renderer = Renderer::new().unwrap();
            eprintln!("paraLLEl-RDP device: {}", renderer.rdp().device());
            assert!(session.attach_renderer(renderer));
        }
        let mode = match std::env::var("PINCH64_PROBE_DISJOINT_DMA").as_deref() {
            Ok("join") => pinch64_core::RdpPublicationMode::JoinLoadWithDisjointDma,
            Ok("join-draw") => pinch64_core::RdpPublicationMode::JoinDrawWithDisjointDma,
            Ok("join-pages") => pinch64_core::RdpPublicationMode::JoinDrawAcrossDisjointPages,
            Ok(_) => pinch64_core::RdpPublicationMode::DisjointDma,
            _ => pinch64_core::RdpPublicationMode::BoundaryProbe,
        };
        experimental.enable_rdp_publication_probe(mode);
        for field in 1..=27 {
            if field == 27 {
                let stats = experimental.finish_rdp_publication_probe();
                assert!(stats.publications > 0);
                assert!(!stats.bursts.is_empty());
                if mode != pinch64_core::RdpPublicationMode::BoundaryProbe {
                    assert!(stats.dma_write_beats > 0);
                }
                eprintln!("one pending publication: {stats:?}");
                assert!(experimental.snapshot().is_some());
            }
            for session in [&mut serial, &mut experimental] {
                assert_eq!(
                    session.run_field(ControllerState::default()),
                    CartridgeField::Field,
                    "field {field}"
                );
            }
            assert_eq!(
                serial.take_audio(),
                experimental.take_audio(),
                "field {field}"
            );
            assert_eq!(serial.save(), experimental.save(), "field {field}");
            let a = serial.frame().unwrap();
            let b = experimental.frame().unwrap();
            assert_eq!((a.width, a.height), (b.width, b.height), "field {field}");
            assert!(a.rgba == b.rgba, "scanout field {field}");
            let serial_state = serial.machine().state_digest();
            assert_eq!(
                serial_state,
                experimental.machine().state_digest(),
                "field {field}"
            );
            let ticks = serial.machine().observe_cpu().time.ticks();
            assert_eq!(ticks, experimental.machine().observe_cpu().time.ticks());
            let rgb: Vec<_> = a
                .rgba
                .iter()
                .flat_map(|[r, g, b, _]| [*r, *g, *b])
                .collect();
            eprintln!(
                "field {field}: ticks {ticks}, state {}, RGB {}",
                hex(&serial_state),
                hex(&Sha256::digest(&rgb))
            );
        }
    }

    /// Boot a guest that submits `list` once, then idles.
    fn submit_once(list: Vec<u32>) -> CartridgeSession {
        let mut guest = Guest::default().video();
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
    fn a_16_bit_image_at_an_odd_address_starts_at_its_pixel() {
        // paraLLEl-RDP indexes a 16-bit color image by halfword
        // (`push.addr_index = fb.addr >> 1` in rdp_renderer.cpp), so the
        // image at FB + 1 is drawn from FB.
        let session = submit_once(vec![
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
        ]);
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

    /// A state taken between two submissions restores into another session
    /// with a fresh renderer, which then draws the second submission exactly
    /// as the uninterrupted session does. The second submission is only a
    /// COPY-mode texture rectangle: it relies on the first one's color image,
    /// scissor, other modes, tile and the texel its Load Tile put in TMEM.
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
            0x2900_0000, // SYNC_FULL
            0,
        ];
        let second = vec![
            0x2400_0000 | (LINE * 4 + 4), // TEXTURE_RECTANGLE to (0, LINE + 1)
            LINE * 4,                     // tile 0 from (0, LINE)
            0,                            // s = t = 0
            0x1000_0400,                  // dsdx 4.0 (COPY), dtdy 1.0
            0x2900_0000,                  // SYNC_FULL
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
        let frame = session.frame().unwrap().pixel(0, LINE);

        let mut restored = guest.boot();
        assert!(restored.attach_renderer(Renderer::new().unwrap()));
        assert_eq!(restored.restore(&snapshot), Ok(()));
        assert!(restored.frame().is_none(), "the frame waits for a field");
        for _ in 0..after {
            field(&mut restored);
        }
        assert_eq!(pixel(&restored), Some(vec![0xf8, 0x01]));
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
    /// The test does not sample the tile, so it does not check its clamp
    /// flags or size.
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

    #[test]
    fn a_session_halted_with_a_submission_pending_offers_no_state() {
        // Nine 1 MiB transfers of zero (No Op) commands exceed the core's
        // capture budget of 2^20 doublewords before the fill's submission, so
        // the renderer cannot complete it and the submission stays pending.
        let mut guest = Guest::default().video().tap(|code| {
            code.push(0x3c08_a410); // lui t0, DPC
            code.push(0x340b_0009); // ori t3, zero, 9
            code.extend(store(0x00, 0x0020_0000)); // loop: DPC_START
            code.extend(store(0x04, 0x0030_0000)); // DPC_END
            code.push(0x256b_ffff); // addiu t3, t3, -1
            code.push(0x1560_fff8); // bne t3, zero, loop
            code.push(0);
        });
        guest = guest.fill_red().idle();
        let mut session = guest.boot();
        assert!(session.attach_renderer(Renderer::new().unwrap()));
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Halted(Halt::Render(RenderError::IncompleteCapture))
        );
        assert!(session.machine().rdp_output_pending());
        assert!(session.snapshot().is_none());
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
        assert!(session.frame().is_some());
        session.reset();
        // Fresh RDP state: no frame until the next field start.
        assert!(session.frame().is_none());
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        assert_eq!(session.machine().state_digest(), first);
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
fn reset_with_controller_pak_inserts_those_contents() {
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
    session.reset_with_controller_pak(loaded.clone());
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
    session.reset_with_controller_pak(Box::new([0; CONTROLLER_PAK_BYTES]));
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

#[test]
fn skipped_idle_loops_match_the_stepping_ir_engine_at_every_boundary() {
    for mapped in [false, true] {
        idle_loops_match_the_stepping_ir_engine(mapped);
    }
}

fn idle_loops_match_the_stepping_ir_engine(mapped: bool) {
    // The integer IR engine never skips, so from one snapshot it is a
    // full-state oracle for the reference's skip. Requests end at short
    // budgets, events and a stop on the delay slot, and a long chain of
    // requests crosses timer and VI interrupts.
    let mut session = interrupting_idle_guest(0, mapped).boot();
    session.run_field(ControllerState::default());
    let snapshot = session.machine().snapshot();
    let mut reference = Machine::new(VirtualAddress(0));
    let mut ir = Machine::new(VirtualAddress(0));
    reference.restore(&snapshot);
    ir.restore(&snapshot);
    let pc = reference.observe_cpu().pc;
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
    assert!(reference.idle_ticks_skipped() > 1_000_000);
    assert_eq!(ir.idle_ticks_skipped(), 0);

    // A stop on the delay slot ends the request there from either word.
    // (The skip also refuses a window with a stop on its delay slot. Each
    // request clears the idle hint, so the delay-slot boundary of the same
    // request is checked first and that guard stays defensive.)
    let branch = PhysicalAddress((pc.0 & 0x1fff_ffff) as u32);
    assert_eq!(snapshot_word(&snapshot, branch), Some(0x1000_ffff));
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
