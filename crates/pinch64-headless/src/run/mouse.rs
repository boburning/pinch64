// SPDX-License-Identifier: GPL-3.0-or-later

//! A virtual N64 Mouse driven by the input script.

use pinch64_core::ControllerState;
use pinch64_host::{CartridgeSession, MOUSE_BUTTONS, MouseInput};

#[derive(clap::Args, Default)]
pub struct MouseOptions {
    /// Plug an N64 Mouse into controller port 1–4 at boot, in place of its
    /// controller and with no Pak. The input script's entry for that port
    /// drives it: A and B are the left and right buttons, and the stick
    /// values are the motion added before each request while the entry
    /// holds, positive to the right and upward. A game's read returns the
    /// motion since its previous read, each axis saturating at a signed
    /// byte. A --movie-out movie names the mouse's port and --movie plugs
    /// it in there; traces and poll input do not cover the mouse.
    #[arg(long, value_name = "PORT", value_parser = clap::value_parser!(u8).range(1..=4), conflicts_with_all = ["movie", "verify_trace", "poll_input"])]
    pub(super) mouse: Option<u8>,
}

impl MouseOptions {
    /// Plug in the mouse, into a movie's port if `movie` names one,
    /// returning its port counted from 0.
    pub fn start(
        &self,
        session: &mut CartridgeSession,
        movie: Option<u8>,
    ) -> Result<Option<usize>, String> {
        let Some(port) = movie.or(self.mouse) else {
            return Ok(None);
        };
        let port = usize::from(port - 1);
        if !session.attach_mouse(port) {
            let from = if movie.is_some() {
                "the movie's `mouse` line names"
            } else {
                "--mouse"
            };
            return Err(format!(
                "{from} port {}, which must be free of Paks and the Voice Recognition Unit",
                port + 1
            ));
        }
        Ok(Some(port))
    }
}

/// Move the mouse in `port` by the script's entry for it, before a request.
/// The port then takes no controller input.
pub fn apply(
    session: &mut CartridgeSession,
    port: usize,
    ports: &mut [Option<ControllerState>; 4],
) {
    let state = ports[port].take().unwrap_or_default();
    let input = MouseInput {
        buttons: state.buttons & MOUSE_BUTTONS,
        x: state.x.into(),
        y: state.y.into(),
    };
    assert!(
        session.move_mouse(input),
        "a running session's mouse takes input"
    );
}
