// SPDX-License-Identifier: GPL-3.0-or-later

//! A session rendering on a frontend's Vulkan device, as the libretro core
//! does after context negotiation, against one on its own device.

use super::restore_tests::{field, image};
use super::*;
use pinch64_rdp::test_support::TestFrontend;

fn run(session: &mut CartridgeSession) {
    assert_eq!(
        session.run_field_with_controllers(
            ControllerState::default(),
            [Some(ControllerState::default()), None, None],
        ),
        CartridgeField::Field
    );
    session.finish_drawing();
}

fn boot() -> CartridgeSession {
    CartridgeSession::boot(image(), Some(vec![0x44; 32 * 1024].into())).unwrap()
}

#[test]
fn a_frontend_device_session_survives_context_loss_like_an_owned_one() {
    // Machine digests after field 1, field 2, and field 1 after a reset, with
    // a renderer on the session's own device.
    let mut owned = boot();
    assert!(owned.attach_renderer(Renderer::new().unwrap()));
    let mut expected = Vec::new();
    field(&mut owned, [31, 0, 0]);
    expected.push(owned.machine().state_digest());
    field(&mut owned, [0, 31, 0]);
    expected.push(owned.machine().state_digest());
    owned.reset();
    field(&mut owned, [31, 0, 0]);
    expected.push(owned.machine().state_digest());
    drop(owned);

    // Declared first, so dropped after every renderer on its device.
    let frontend = TestFrontend::new().unwrap();
    let mut session = boot();
    let renderer = Renderer::on_device_with_rdram_bytes(
        frontend.device(),
        session.renderer_rdram_bytes(),
        pinch64_rdp::RenderScale::Native,
    )
    .unwrap();
    eprintln!("frontend device: {}", renderer.rdp().device());
    assert!(session.attach_renderer(renderer));
    run(&mut session);
    assert_eq!(session.machine().state_digest(), expected[0]);
    // Images replace CPU frames.
    assert_eq!(session.frame(), None);
    let image = session.undelivered_image().expect("a visible field");
    assert_eq!(session.deliver_image(), Some(image));
    assert_eq!(session.undelivered_image(), None);
    assert_eq!(session.deliver_image(), None);

    // The frontend destroys its context: nothing may keep its device.
    assert!(session.detach_renderer());
    // Still attached, as a renderer awaiting its rebuild.
    assert!(session.renderer_attached() && session.renderer_recovery_pending());
    assert!(session.renderer.is_none() && session.retired_renderer.is_none());
    assert!(session.render_device.is_none());
    assert_eq!(session.undelivered_image(), None);
    // A failed rebuild halts rather than running without a renderer, and a
    // later context retries it.
    let failure = RenderError::Renderer(pinch64_rdp::RdpError::Internal);
    assert_eq!(
        session.reattach_renderer_with(frontend.device(), |_, rebuild| {
            assert!(rebuild.is_some(), "a rebuild, not a fresh renderer");
            Err(failure.clone())
        }),
        Err(failure.clone())
    );
    assert_eq!(session.halted(), Some(&Halt::Render(failure.clone())));
    let halted_digest = session.machine().state_digest();
    assert!(matches!(
        session.run_field_with_controllers(ControllerState::default(), [None; 3]),
        CartridgeField::Halted(_)
    ));
    assert_eq!(session.machine().state_digest(), halted_digest);
    assert_eq!(session.reattach_renderer(frontend.device()), Ok(true));
    assert!(!session.renderer_recovery_pending());
    assert_eq!(session.halted(), None);
    run(&mut session);
    assert_eq!(session.machine().state_digest(), expected[1]);
    assert!(session.deliver_image().is_some());

    // A reset while detached starts a fresh renderer on reattachment.
    assert!(session.detach_renderer());
    session.reset();
    assert!(session.renderer_recovery_pending());
    assert_eq!(
        session.reattach_renderer_with(frontend.device(), |_, rebuild| {
            assert!(rebuild.is_none(), "a fresh renderer after a reset");
            Err(failure.clone())
        }),
        Err(failure.clone())
    );
    assert!(session.renderer_recovery_pending());
    assert_eq!(session.reattach_renderer(frontend.device()), Ok(true));
    assert_eq!(session.halted(), None);
    run(&mut session);
    assert_eq!(session.machine().state_digest(), expected[2]);
    assert!(session.deliver_image().is_some());

    // An attached reset keeps the replaced renderer, whose image the
    // frontend may still draw, until the new renderer delivers.
    session.reset();
    assert!(session.retired_renderer.is_some());
    run(&mut session);
    assert_eq!(session.machine().state_digest(), expected[2]);
    assert_ne!(session.deliver_image(), None);
    assert!(session.retired_renderer.is_none());
}

#[test]
fn reattaching_a_live_session_cannot_retarget_the_next_restore() {
    let frontend = TestFrontend::new().unwrap();
    let mut session = boot();
    assert!(session.attach_renderer(Renderer::new().unwrap()));
    assert_eq!(session.reattach_renderer(frontend.device()), Ok(false));
    assert!(!session.render_device.as_ref().unwrap().is_frontend());
}
