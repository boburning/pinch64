// SPDX-License-Identifier: GPL-3.0-or-later

//! The Android game worker's session. Keep the machine, graphics and
//! storage lock together, on the thread that created them.

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
mod platform;
mod progress;

use pinch64_core::{CartridgeImage, ControllerState};
use pinch64_host::{
    CartridgeField, CartridgeSession, LaunchHardware, OUTPUT_RATE, RdpDevice, Renderer, Resampler,
    Scanout, gameplay_input,
};
use progress::Progress;
use std::path::Path;

struct Game {
    session: CartridgeSession,
    progress: Option<Progress>,
    resampler: Resampler,
    pcm: Vec<[i16; 2]>,
    held: u16,
    pressed: u16,
}

impl Game {
    fn open(root: &Path, bytes: Vec<u8>) -> Result<Self, String> {
        let image =
            CartridgeImage::from_bytes(bytes).map_err(|e| format!("Cannot open game: {e}."))?;
        let plan = LaunchHardware::for_play(&image, None, false);
        if plan.joybus_clock {
            return Err("This build does not support cartridges with a clock.".into());
        }
        let mut progress = image
            .save_capacity()
            .map(|size| Progress::open(root, image.sha256(), size))
            .transpose()
            .map_err(
                |_| "Cannot open the cartridge save. Check its size, history and other sessions.",
            )?;
        let save = progress.as_ref().and_then(Progress::mounted);
        let mut session = CartridgeSession::boot_image_to_play(image, save, plan.hardware, None)
            .map_err(|e| format!("Cannot start game: {e}."))?;
        let renderer = Renderer::on_device(RdpDevice::Own, plan.hardware.expansion_pak)
            .map_err(|e| format!("Cannot draw this game: {e}."))?;
        if !session.attach_renderer(renderer) {
            return Err("Cannot attach graphics to this game.".into());
        }
        if let Some(file) = &mut progress {
            file.baseline(session.save().ok_or("Missing cartridge save board.")?);
        }
        Ok(Self {
            session,
            progress,
            resampler: Resampler::new(OUTPUT_RATE),
            pcm: Vec::new(),
            held: 0,
            pressed: 0,
        })
    }

    fn ticks(&self) -> u64 {
        self.session.machine().observe_cpu().time.ticks()
    }

    fn button(&mut self, mask: u16, down: bool) {
        if down {
            self.held |= mask;
            // A tap can finish before a single slow field does. Give the
            // guest a chance to poll it, including across blank VI fields.
            self.pressed |= mask;
        } else {
            self.held &= !mask;
        }
    }

    fn pause(&mut self) {
        self.pressed = 0;
        self.held = 0;
        self.pcm.clear();
        self.resampler.reset();
    }

    fn run(&mut self) -> Result<Option<Scanout>, String> {
        let before = self.ticks();
        let input = ControllerState {
            buttons: self.held | self.pressed,
            ..Default::default()
        };
        let outcome = self
            .session
            .run_field(gameplay_input(input, ControllerState::default()));
        if self
            .session
            .machine()
            .last_cartridge_poll(0)
            .is_some_and(|(at, _)| at.ticks() >= before)
        {
            self.pressed = 0;
        }
        self.pcm.clear();
        for batch in self.session.take_audio() {
            self.resampler.process(&batch, 1.0, &mut self.pcm);
        }
        self.save(false)?;
        match outcome {
            CartridgeField::Field => Ok(self.session.take_frame()),
            CartridgeField::NoField if self.session.boot_refused() => {
                Err("Boot code rejected the game.".into())
            }
            CartridgeField::NoField => Ok(None),
            CartridgeField::Halted(reason) => Err(format!("Game stopped: {reason:?}")),
        }
    }

    fn save(&mut self, closing: bool) -> Result<(), String> {
        if let Some(file) = &mut self.progress {
            let bytes = self.session.save().ok_or("Missing cartridge save board.")?;
            file.commit(bytes, closing).map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    "Save changed outside this session. Restore the original file and retry."
                } else {
                    "Could not save. Check storage, then retry End game."
                }
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../pinch64-desktop/tests/support/mod.rs"]
mod guest;

#[cfg(test)]
mod tests {
    use super::*;
    use pinch64_core::Engine;

    #[test]
    fn rendered_cartridge_samples_a_tap_and_cold_boot_reads_the_previous_save() {
        let dir = tempfile::tempdir().unwrap();
        let rom = guest::probe::probe_with_prefix(guest::count_sram(0xc00), true, false, 0);
        let mut game = Game::open(dir.path(), rom.clone()).unwrap();
        assert_eq!(game.session.engine(), Engine::Exact);
        let draw = |game: &mut Game| {
            for _ in 0..32 {
                if let Some(frame) = game.run().unwrap() {
                    let [r, g, b, _] = frame.pixel(frame.width / 2, frame.height / 2);
                    if [r >> 3, g >> 3, b >> 3] == [31, 0, 0] {
                        return;
                    }
                }
            }
            panic!("guest fill did not reach VI");
        };
        draw(&mut game);
        assert_eq!(&game.session.save().unwrap()[..4], &[0; 4]);
        game.button(0x8000, true);
        game.button(0x8000, false);
        let mut last = game.ticks();
        for expected in [0x80, 0] {
            game.run().unwrap();
            let (at, bytes) = game.session.machine().last_cartridge_poll(0).unwrap();
            assert!(at.ticks() > last);
            assert_eq!(bytes, [expected, 0, 0, 0]);
            last = at.ticks();
        }
        game.button(0x4000, true);
        game.pause();
        game.run().unwrap();
        let (at, bytes) = game.session.machine().last_cartridge_poll(0).unwrap();
        assert!(at.ticks() > last);
        assert_eq!(bytes, [0; 4]);
        game.save(true).unwrap();
        drop(game);
        assert!(Game::open(dir.path(), vec![0; 4096]).is_err());
        let mut swapped = rom;
        for pair in swapped.chunks_exact_mut(2) {
            pair.swap(0, 1);
        }
        let mut game = Game::open(dir.path(), swapped).unwrap();
        draw(&mut game);
        assert_eq!(&game.session.save().unwrap()[..4], &1u32.to_be_bytes());
    }
}
