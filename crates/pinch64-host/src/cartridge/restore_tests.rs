// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use pinch64_rdp::RdpError;

const TARGET_SAVE: u32 = 0x1122_3344;
const LIVE_SAVE: u32 = 0x5566_7788;
const RED: u32 = 0xf801_f801;
const GREEN: u32 = 0x07c1_07c1;

/// First field: write the target save and render red. After that field
/// begins, the guest writes its live save, renders green and queues PCM.
pub(super) fn image() -> Vec<u8> {
    const SEGMENT: u32 = 0x400;
    const SAVE_TARGET: u32 = 0x800;
    const SAVE_LIVE: u32 = 0x808;
    const DRAW_RED: u32 = 0x900;
    const DRAW_GREEN: u32 = 0x940;
    const PCM: u32 = 0xa00;
    const FRAMEBUFFER: u32 = 0x0010_0000;

    fn store(code: &mut Vec<u32>, register: u32, value: u32) {
        code.extend([
            0x3c09_0000 | value >> 16,    // lui t1, high word
            0x3529_0000 | value & 0xffff, // ori t1, low word
            0xad09_0000 | register,       // sw t1, register(t0)
        ]);
    }

    fn save(code: &mut Vec<u32>, record: u32) {
        code.push(0x3c08_a460); // t0 = PI
        for (register, value) in [(0x00, record), (0x04, 0x0800_0000), (0x08, 7)] {
            store(code, register, value);
        }
        code.extend([
            0x8d09_0010, // poll PI_STATUS.DMA_BUSY
            0x3129_0001,
            0x1520_fffd,
            0,
        ]);
        store(code, 0x10, 2); // acknowledge PI
    }

    fn draw(code: &mut Vec<u32>, list: u32) {
        code.push(0x3c08_a410); // t0 = DPC
        store(code, 0, list);
        store(code, 4, list + 48);
    }

    let mut code = Vec::new();
    save(&mut code, SAVE_TARGET);
    draw(&mut code, DRAW_RED);
    code.push(0x3c08_a440); // t0 = VI
    for (register, value) in [
        (0x04, FRAMEBUFFER),
        (0x08, 640),
        (0x14, 0x03e5_2239),
        (0x18, 0x020d),
        (0x1c, 0x0c15),
        (0x20, 0x0c15_0c15),
        (0x24, 0x006c_02ec),
        (0x28, 0x0025_01ff),
        (0x2c, 0x000e_0204),
        (0x30, 0x400),
        (0x34, 0x400),
        (0x00, 0x3302),
    ] {
        store(&mut code, register, value);
    }
    // Wait until after the first VI image begins at V_CURRENT=36.
    code.extend([0x8d09_0010, 0x2d29_0064, 0x1520_fffd, 0]);
    save(&mut code, SAVE_LIVE);
    draw(&mut code, DRAW_GREEN);
    code.push(0x3c08_a450); // t0 = AI
    for (register, value) in [
        (0x10, 1520), // sample clock divider minus one
        (0x14, 15),
        (0x08, 1),
        (0x00, PCM),
        (0x04, 8), // two stereo samples
    ] {
        store(&mut code, register, value);
    }
    code.extend([0x1000_ffff, 0]);

    let fill = |address, color| {
        (
            address,
            [
                0x3f10_027f,
                FRAMEBUFFER, // 640-pixel RGBA16 image
                0x2d00_0000,
                0x009f_c3c0, // scissor
                0x2f30_0000,
                0, // fill cycle
                0x3700_0000,
                color,
                0x369f_c3bc,
                0, // fill rectangle
                0x2900_0000,
                0, // SyncFull
            ],
        )
    };
    let mut append = |address: u32, data: &[u32]| {
        let offset = ((address - SEGMENT) / 4) as usize;
        assert!(code.len() <= offset);
        code.resize(offset, 0);
        code.extend_from_slice(data);
    };
    append(SAVE_TARGET, &[TARGET_SAVE, 0]);
    append(SAVE_LIVE, &[LIVE_SAVE, 0]);
    for (address, list) in [fill(DRAW_RED, RED), fill(DRAW_GREEN, GREEN)] {
        append(address, &list);
    }
    append(PCM, &[0x0064_ff9c, 0x0065_ff9b]);

    let mut rom =
        include_bytes!("../../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
    rom[0x10..0x14].copy_from_slice(&(4 * code.len() as u32).to_be_bytes());
    rom[0x3c..0x40].copy_from_slice(b"EDE\x30"); // SRAM 32 KiB
    rom.extend(code.into_iter().flat_map(u32::to_be_bytes));
    rom
}

pub(super) fn field(session: &mut CartridgeSession, color: [u8; 3]) {
    assert_eq!(
        session.run_field_with_controllers(
            ControllerState::default(),
            [Some(ControllerState::default()), None, None],
        ),
        CartridgeField::Field
    );
    let frame = session.frame().unwrap();
    let [r, g, b, _] = frame.pixel(320, 120);
    assert_eq!([r >> 3, g >> 3, b >> 3], color);
}

fn pak(byte: u8) -> Option<Accessory> {
    Some(Accessory::ControllerPak(Box::new(
        [byte; CONTROLLER_PAK_BYTES],
    )))
}

fn media(session: &CartridgeSession, save: u32, pak_byte: u8) {
    assert_eq!(session.save().unwrap()[..4], save.to_be_bytes());
    assert_eq!(session.extra_controller_pak(1).unwrap()[0], pak_byte);
}

#[test]
fn failed_renderer_rebuild_keeps_confirmed_progress_and_can_be_retried() {
    let mut session = CartridgeSession::boot(image(), Some(vec![0x44; 32 * 1024].into())).unwrap();
    assert!(session.set_extra_accessory(1, pak(0x11)));
    let renderer = Renderer::new().unwrap();
    eprintln!("restore recovery: {}", renderer.rdp().device());
    assert!(session.attach_renderer(renderer));
    field(&mut session, [31, 0, 0]);
    media(&session, TARGET_SAVE, 0x11);
    let target_digest = session.machine().state_digest();
    let snapshot = session.snapshot().unwrap();

    assert!(session.set_extra_accessory(1, Some(Accessory::RumblePak)));
    let other_pak = session.snapshot().unwrap();
    assert!(session.set_extra_accessory(1, pak(0x22)));
    field(&mut session, [0, 31, 0]);
    media(&session, LIVE_SAVE, 0x22);
    let live_frame = session.frame().unwrap().clone();
    let live_digest = session.machine().state_digest();
    {
        let mut other_hardware = snapshot.clone();
        let hardware = &mut other_hardware.header.hardware;
        hardware.expansion_pak = !hardware.expansion_pak;
        assert_eq!(
            session.prepare_restore_with(&other_hardware, None, |_, _, _, _| panic!(
                "identity must match first"
            )),
            Err(RestoreError::OtherHardware)
        );
    }
    assert_eq!(
        session.prepare_restore_with(&other_pak, None, |_, _, _, _| panic!(
            "must reject before rebuild"
        )),
        Err(RestoreError::OtherAccessories)
    );
    assert!(session.renderer_device().is_some());
    assert_eq!(session.frame(), Some(&live_frame));
    assert_eq!(session.machine().state_digest(), live_digest);
    media(&session, LIVE_SAVE, 0x22);
    let late_failure = RenderError::Renderer(RdpError::Internal);
    let mut colors = Vec::new();
    assert_eq!(
        session.prepare_restore_with(&snapshot, None, |retired, bytes, state, continuation| {
            assert_eq!(retired.is_some(), colors.is_empty());
            let color = state.commands.iter().find(|[kind, _]| kind >> 24 == 0x37);
            colors.push(color.unwrap()[1]);
            let candidate = Renderer::rebuild_after(
                retired,
                &pinch64_rdp::RdpDevice::Own,
                bytes,
                pinch64_rdp::RenderScale::Native,
                state,
                continuation,
            )?;
            if colors.len() == 1 {
                // Fail after a real rebuild, so the rejected GPU work has
                // to be retired before the old renderer can be recreated.
                drop(candidate);
                Err(late_failure.clone())
            } else {
                Ok(candidate)
            }
        }),
        Err(RestoreError::Renderer {
            error: late_failure,
            recovery_error: None,
        })
    );
    assert_eq!(colors, [RED, GREEN]);
    media(&session, LIVE_SAVE, 0x22);
    assert_eq!(session.machine().state_digest(), live_digest);
    assert_eq!(session.frame(), Some(&live_frame));
    assert!(!session.renderer_recovery_pending());
    assert_eq!(session.halted(), None);
    assert!(!session.recover_renderer().unwrap());

    let create_failure = RenderError::Renderer(RdpError::NoDevice);
    let mut attempts = 0;
    assert_eq!(
        session.prepare_restore_with(&snapshot, None, |_, _, _, _| {
            attempts += 1;
            Err(create_failure.clone())
        }),
        Err(RestoreError::Renderer {
            error: create_failure.clone(),
            recovery_error: Some(create_failure.clone()),
        })
    );
    assert_eq!(attempts, 2);
    assert!(session.renderer_recovery_pending());
    assert!(session.renderer_device().is_none());
    assert_eq!(
        session.halted(),
        Some(&Halt::Render(create_failure.clone()))
    );
    assert_eq!(
        session.run_field(ControllerState::default()),
        CartridgeField::Halted(Halt::Render(create_failure.clone()))
    );
    media(&session, LIVE_SAVE, 0x22);
    assert_eq!(session.machine().state_digest(), live_digest);
    assert_eq!(session.frame(), Some(&live_frame));
    assert!(session.snapshot().is_none());

    assert!(session.recover_renderer().unwrap());
    assert!(session.renderer_device().is_some());
    assert!(!session.renderer_recovery_pending());
    assert_eq!(session.halted(), None);
    assert_eq!(session.machine().state_digest(), live_digest);
    assert_eq!(session.frame(), Some(&live_frame));
    let samples: Vec<_> = session
        .take_audio()
        .into_iter()
        .flat_map(|batch| batch.samples)
        .collect();
    assert_eq!(samples, [[100, -100], [101, -101]]);
    field(&mut session, [0, 31, 0]);

    session.restore(&snapshot).unwrap();
    media(&session, TARGET_SAVE, 0x11);
    assert_eq!(session.machine().state_digest(), target_digest);
    assert!(session.frame().is_none());
    field(&mut session, [0, 31, 0]);
    media(&session, LIVE_SAVE, 0x11);
    let samples: Vec<_> = session
        .take_audio()
        .into_iter()
        .flat_map(|batch| batch.samples)
        .collect();
    assert_eq!(samples, [[100, -100], [101, -101]]);

    // Recovery restores the pre-existing halt immediately for observers.
    let guest_halt = Halt::Machine(ExecutionExit::UnsupportedInstruction { word: u32::MAX });
    session.halt(guest_halt.clone());
    assert!(
        session
            .prepare_restore_with(&snapshot, None, |_, _, _, _| Err(create_failure.clone()))
            .is_err()
    );
    assert!(session.renderer_recovery_pending());
    assert!(session.renderer_device().is_none());
    assert!(session.recover_renderer().unwrap());
    assert!(session.renderer_device().is_some());
    assert_eq!(session.halted(), Some(&guest_halt));

    // A deliberate reset is also possible while the renderer is absent.
    assert!(
        session
            .prepare_restore_with(&snapshot, None, |_, _, _, _| Err(create_failure.clone()))
            .is_err()
    );
    session.reset();
    assert!(!session.renderer_recovery_pending());
    assert_eq!(session.halted(), None);
    media(&session, LIVE_SAVE, 0x11);
    assert!(session.frame().is_none());
    field(&mut session, [31, 0, 0]);
}

/// Every renderer the session builds in place of a 2x one keeps its scale:
/// on cold boot, restore, reattachment with and without a rebuild, and
/// recovery.
#[test]
fn replacement_renderers_keep_the_attached_scale() {
    use pinch64_rdp::{RdpDevice, RenderScale};

    let scale = |session: &CartridgeSession| session.renderer.as_ref().unwrap().rdp().scale();
    let mut session = CartridgeSession::boot(image(), None).unwrap();
    let renderer = Renderer::scaled(RdpDevice::Own, false, RenderScale::Double).unwrap();
    assert!(session.attach_renderer(renderer));
    field(&mut session, [31, 0, 0]);
    let snapshot = session.snapshot().unwrap();

    session.reset();
    assert_eq!(scale(&session), RenderScale::Double, "cold boot");
    field(&mut session, [31, 0, 0]);
    session.restore(&snapshot).unwrap();
    assert_eq!(scale(&session), RenderScale::Double, "restore");

    assert!(session.detach_renderer());
    assert_eq!(session.reattach_renderer(RdpDevice::Own), Ok(true));
    assert_eq!(
        scale(&session),
        RenderScale::Double,
        "reattach with rebuild"
    );

    assert!(session.detach_renderer());
    session.reset();
    assert_eq!(session.reattach_renderer(RdpDevice::Own), Ok(true));
    assert_eq!(scale(&session), RenderScale::Double, "fresh reattach");

    // A failed restore leaves recovery pending; recovery rebuilds at 2x.
    let failure = RenderError::Renderer(pinch64_rdp::RdpError::Internal);
    assert!(
        session
            .prepare_restore_with(&snapshot, None, |_, _, _, _| Err(failure.clone()))
            .is_err()
    );
    assert!(session.renderer_recovery_pending());
    assert!(session.recover_renderer().unwrap());
    assert_eq!(scale(&session), RenderScale::Double, "recovery");
}

/// The gamma dither choice is display policy. Every renderer the session
/// builds in place of the attached one keeps it, as it keeps the scale, and
/// a snapshot is the same bytes with it on or off, so it restores into a
/// session with the other choice, which keeps its own.
#[test]
fn replacement_renderers_keep_the_gamma_dither_choice_and_no_snapshot_holds_it() {
    use pinch64_rdp::RdpDevice;

    let boot = |dither: bool| {
        let mut session = CartridgeSession::boot(image(), None).unwrap();
        let mut renderer = Renderer::new().unwrap();
        assert!(renderer.rdp().vi_gamma_dither(), "on by default");
        renderer.set_vi_gamma_dither(dither);
        assert!(session.attach_renderer(renderer));
        assert_eq!(session.vi_gamma_dither(), Some(dither));
        field(&mut session, [31, 0, 0]);
        session
    };
    let mut session = boot(false);
    let mut dithered = boot(true);
    let snapshot = session.snapshot().unwrap();
    assert_eq!(
        snapshot.to_bytes(),
        dithered.snapshot().unwrap().to_bytes(),
        "a snapshot does not hold the choice"
    );

    session.reset();
    assert_eq!(session.vi_gamma_dither(), Some(false), "cold boot");
    field(&mut session, [31, 0, 0]);
    session.restore(&snapshot).unwrap();
    assert_eq!(session.vi_gamma_dither(), Some(false), "restore");
    // The other session takes the same snapshot and stays as it was.
    dithered.restore(&snapshot).unwrap();
    assert_eq!(dithered.vi_gamma_dither(), Some(true), "restore");

    assert!(session.detach_renderer());
    assert_eq!(session.vi_gamma_dither(), None);
    assert_eq!(session.reattach_renderer(RdpDevice::Own), Ok(true));
    assert_eq!(
        session.vi_gamma_dither(),
        Some(false),
        "reattach with rebuild"
    );

    assert!(session.detach_renderer());
    session.reset();
    assert_eq!(session.reattach_renderer(RdpDevice::Own), Ok(true));
    assert_eq!(session.vi_gamma_dither(), Some(false), "fresh reattach");

    // A failed restore leaves recovery pending; recovery keeps the choice.
    let failure = RenderError::Renderer(pinch64_rdp::RdpError::Internal);
    assert!(
        session
            .prepare_restore_with(&snapshot, None, |_, _, _, _| Err(failure.clone()))
            .is_err()
    );
    assert!(session.renderer_recovery_pending());
    assert!(session.recover_renderer().unwrap());
    assert_eq!(session.vi_gamma_dither(), Some(false), "recovery");
}
