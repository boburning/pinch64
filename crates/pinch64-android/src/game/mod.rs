// SPDX-License-Identifier: GPL-3.0-or-later

//! The Android game worker's session. Keep the machine, graphics and
//! storage lock together, on the thread that created them.

#[cfg(target_os = "android")]
mod android;
mod confirmation;
mod lifecycle;
mod pictures;
#[cfg(target_os = "android")]
mod platform;
mod progress;
#[cfg(all(test, not(target_os = "android")))]
mod window_tests;
mod worker;

use pictures::{Pictures, Ready};
use pinch64_core::{CartridgeImage, ControllerState, Engine};
use pinch64_host::{
    Accessory, AutoPak, CartridgeField, CartridgeSession, LaunchHardware, OUTPUT_RATE, RdpDevice,
    Renderer, Resampler, gameplay_input,
};
use progress::{GameCard, Progress};
use std::path::{Path, PathBuf};

/// Whether RSP code can be compiled on this device. On ARM64 Cranelift ends
/// each compilation with the `membarrier` system call. Android 8 and 9 kill an
/// app that makes that call, and a kernel without it makes Cranelift panic.
#[cfg(target_os = "android")]
fn can_compile() -> bool {
    use rustix::thread::{MembarrierQuery, membarrier_query};
    // The first API level whose app filter allows the call, even this query.
    const ANDROID_10: i32 = 29;
    slint::android::AndroidApp::sdk_version() >= ANDROID_10
        && membarrier_query()
            .intersects(MembarrierQuery::PRIVATE_EXPEDITED_SYNC_CORE | MembarrierQuery::GLOBAL)
}

#[cfg(not(target_os = "android"))]
fn can_compile() -> bool {
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    Ready,
    Writing,
    StoppedWhileWriting,
    IncompleteSram,
    IncompleteCard,
}

struct Game {
    saw_field: bool,
    // Revoke queued images and join the reader before dropping the renderer.
    pictures: Pictures,
    session: CartridgeSession,
    progress_root: PathBuf,
    progress: Option<Progress>,
    card: Option<GameCard>,
    resampler: Resampler,
    pcm: Vec<[i16; 2]>,
    held: u16,
    pressed: u16,
}

impl Game {
    #[cfg(test)]
    fn open(root: &Path, bytes: Vec<u8>) -> Result<Self, String> {
        Self::open_with(root, bytes, |_| true)
    }

    fn open_with(
        root: &Path,
        bytes: Vec<u8>,
        wake: impl Fn(Ready) -> bool + Send + 'static,
    ) -> Result<Self, String> {
        let image =
            CartridgeImage::from_bytes(bytes).map_err(|e| format!("Cannot open game: {e}."))?;
        let plan = LaunchHardware::for_play(&image, None, false);
        if plan.joybus_clock {
            return Err("This build does not support cartridges with a clock.".into());
        }
        // Some titles have a small cartridge save and need a card for
        // progress. Resolve before opening either writable destination.
        let pak = AutoPak::at_launch((&image).into())[0];
        let mut progress = if let Some(size) = image.save_capacity() {
            Some(Progress::open(root, image.sha256(), size).map_err(
                |_| "Cannot open the cartridge save. Check its size, history and other sessions.",
            )?)
        } else {
            Progress::require_no_cartridge_progress(root, image.sha256()).map_err(|_| {
                "Cannot use existing cartridge progress. This build found no save board for the game."
            })?;
            None
        };
        let (card, accessory) = match pak {
            AutoPak::ControllerSave | AutoPak::PossibleSave => {
                let (card, bytes) = GameCard::open(root, image.sha256()).map_err(|_| {
                    "Cannot open the Controller Pak. Check its owner, history and other sessions."
                })?;
                (Some(card), Some(Accessory::ControllerPak(bytes)))
            }
            AutoPak::Empty | AutoPak::OptionalRumble => (None, None),
        };
        let save = progress.as_ref().and_then(Progress::mounted);
        let mut session =
            CartridgeSession::boot_image_to_play(image, save, plan.hardware, accessory)
                .map_err(|e| format!("Cannot start game: {e}."))?;
        session.set_engine(Engine::Fast);
        session.set_native_rsp(can_compile());
        let renderer = Renderer::on_device(RdpDevice::Own, plan.hardware.expansion_pak)
            .map_err(|e| format!("Cannot draw this game: {e}."))?;
        if !session.attach_renderer(renderer) {
            return Err("Cannot attach graphics to this game.".into());
        }
        if let Some(file) = &mut progress {
            file.baseline(session.save().ok_or("Missing cartridge save board.")?);
        }
        let pictures =
            Pictures::start(wake).map_err(|e| format!("Cannot start the picture reader: {e}."))?;
        session.set_pending_pictures(true);
        Ok(Self {
            saw_field: false,
            pictures,
            session,
            progress_root: root.to_owned(),
            progress,
            card,
            resampler: Resampler::new(OUTPUT_RATE),
            pcm: Vec::new(),
            held: 0,
            pressed: 0,
        })
    }

    fn ticks(&self) -> u64 {
        self.session.machine().observe_cpu().time.ticks()
    }

    // Reading the counters visits resident plans. Do it once at confirmed
    // End, outside the field loop and before dropping this session.
    fn execution_at_end(&self) -> (Engine, u64) {
        let calls = self.session.machine().rsp_block_stats().segment_calls;
        (self.session.engine(), calls)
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

    fn run(&mut self) -> Result<bool, String> {
        self.pictures.check()?;
        // The four direction controls drive the stick. Use the same digital
        // travel and diagonal limit as the desktop keyboard, with no D-pad bits.
        let buttons = self.held | self.pressed;
        let axis = |positive, negative| match (buttons & positive != 0, buttons & negative != 0) {
            (true, false) => 127,
            (false, true) => -127,
            _ => 0,
        };
        let keys = ControllerState {
            buttons: buttons & !0x0f00,
            x: axis(0x0100u16, 0x0200u16),
            y: axis(0x0800u16, 0x0400u16),
        };
        self.session.begin_controller_polls();
        let outcome = {
            #[cfg(target_os = "android")]
            let _field = android::trace("Pinch64.field");
            self.session
                .run_field(gameplay_input(ControllerState::default(), keys))
        };
        if self.session.machine().cartridge_polls(0).is_some() {
            self.pressed = 0;
        }
        self.pcm.clear();
        for batch in self.session.take_audio() {
            self.resampler.process(&batch, 1.0, &mut self.pcm);
        }
        self.saw_field |= matches!(outcome, CartridgeField::Field);
        // Report storage trouble first, but always hand off the field.
        // Even a clear must displace older pixels while the game is stopped.
        let saved = self.save(false);
        let field = match outcome {
            CartridgeField::Field => self
                .pictures
                .submit(self.session.take_pending_frame())
                .map(|()| true),
            CartridgeField::NoField if self.boot_refused() => {
                Err("Boot code rejected the game.".into())
            }
            CartridgeField::NoField => Ok(false),
            CartridgeField::Halted(reason) => Err(format!("Game stopped: {reason:?}")),
        };
        saved.and(field)
    }

    fn boot_refused(&self) -> bool {
        !self.saw_field && self.session.boot_refused()
    }

    // Both Cancel and waiting for programming to finish require a runnable
    // guest. A rejected boot can still execute its refusal loop.
    fn check_resume(&self) -> Result<(), String> {
        if let Some(reason) = self.session.halted() {
            return Err(format!("Game stopped: {reason:?}"));
        }
        self.pictures.check()?;
        if self.boot_refused() {
            return Err("Boot code rejected the game.".into());
        }
        Ok(())
    }

    // The field can end during an accepted EEPROM or FlashRAM operation.
    // Only normal foreground play may advance it to completion.
    fn prepare_end(&mut self) -> Result<End, String> {
        // A field can return before the last drawing (including a failure)
        // is published. Resolve it without advancing guest time. A lost
        // reader must still allow both saves and a confirmed close.
        self.session.finish_drawing();
        self.pictures.drain();
        let card_pending = self.save(true)?;
        if self.session.machine().cartridge_save_busy() {
            return Ok(if self.check_resume().is_ok() {
                End::Writing
            } else {
                End::StoppedWhileWriting
            });
        }
        // The PI can be partway through a write even though SRAM has no
        // programming delay. Keep the committed prefix. Let the user cancel
        // to finish in play or explicitly discard the remaining transfer.
        Ok(if self.session.machine().cartridge_sram_write_pending() {
            End::IncompleteSram
        } else if card_pending {
            End::IncompleteCard
        } else {
            End::Ready
        })
    }

    // A dialog can outlive a storage error or the checked destination.
    // Cancel can resume a repaired mount, but cannot clear a guest halt.
    fn recheck_end(&mut self, requested: End, close: bool) -> Result<(), String> {
        if self.prepare_end()? != requested || requested == End::Writing {
            return Err("Save status changed. Retry End game.".into());
        }
        if !close {
            self.check_resume()?;
        }
        Ok(())
    }

    fn save_cartridge(&mut self, closing: bool) -> Result<(), &'static str> {
        let Some(file) = &mut self.progress else {
            // A restored save or history would now prevent this same image
            // from opening. Recheck at End and on either dialog answer.
            if closing {
                Progress::require_no_cartridge_progress(
                    &self.progress_root,
                    self.session.cartridge_sha256(),
                )
                .map_err(|_| "Check the cartridge save and its history, then retry End game.")?;
            }
            return Ok(());
        };
        let bytes = self.session.save().ok_or("Missing cartridge save board.")?;
        file.commit(bytes, closing).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                "Save files changed elsewhere. Check the save and its history, then retry End game."
            } else {
                "Could not save. Check storage, then retry End game."
            }
        })
    }

    // A storage failure on either medium must not suppress the other
    // commit. Report a pending guest card write only after both checks.
    fn save(&mut self, closing: bool) -> Result<bool, String> {
        #[cfg(target_os = "android")]
        let _save = android::trace("Pinch64.save");
        let cartridge = self.save_cartridge(closing);
        let card = self.card.as_mut().map_or(Ok(false), |file| {
            let bytes = self.session.controller_pak().ok_or("Missing Controller Pak.")?;
            file.commit(bytes, closing).map_err(|_| {
                "Could not save the Controller Pak. Check storage and card ownership, then retry End game."
            })
        });
        match (cartridge, card) {
            (Err(_), Err(_)) => Err(
                "Could not save the cartridge or Controller Pak. Check storage and retry End game."
                    .into(),
            ),
            (Err(message), _) | (_, Err(message)) => Err(message.into()),
            (Ok(()), Ok(pending)) => Ok(pending),
        }
    }
}

#[cfg(test)]
#[path = "../../../pinch64-desktop/tests/support/mod.rs"]
mod guest;

#[cfg(test)]
mod card_tests;

#[cfg(test)]
mod sram_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn end_distinguishes_requested_execution_from_scalar_rsp_work() {
        use pinch64_fixtures::{compute, image, rsp_compute};

        // Both guests run the same CPU loop with the same VI setup. Only
        // the second starts a repeating scalar and vector RSP program.
        for (code, runs_rsp) in [(compute(), false), (rsp_compute(), true)] {
            let dir = tempfile::tempdir().unwrap();
            let mut game = Game::open(dir.path(), image(&code)).unwrap();
            assert!(game.session.native_rsp());
            assert!(game.run().unwrap());
            let (engine, first) = game.execution_at_end();
            assert_eq!(engine, Engine::Fast);
            assert!(game.run().unwrap());
            // A request for the next field cannot describe the last one.
            game.session.set_engine(Engine::Exact);
            game.recheck_end(End::Ready, true).unwrap();
            let before = game.session.machine().state_digest();
            let (engine, last) = game.execution_at_end();
            assert_eq!(game.session.machine().state_digest(), before);
            assert_eq!(engine, Engine::Fast);
            if runs_rsp {
                assert!(last > first);
            } else {
                assert_eq!((first, last), (0, 0));
            }
        }
    }

    #[test]
    fn refusal_pattern_only_identifies_a_rejected_boot_before_the_first_field() {
        let dir = tempfile::tempdir().unwrap();
        let mut game = Game::open(dir.path(), guest::rom(guest::refusal())).unwrap();
        assert_eq!(
            game.run().err().as_deref(),
            Some("Boot code rejected the game.")
        );
        assert!(game.recheck_end(End::Ready, false).is_err());
        drop(game);

        let mut code = guest::vi_ntsc(0x2000);
        // Wait through a field, switch off the VI and enter the very same loop.
        code.extend([0x3c0a_000c, 0x254a_ffff, 0x1540_fffe, 0]);
        code.push(0x3c08_a440);
        code.extend(guest::store(0, 0));
        code.extend(guest::refusal());
        let mut game = Game::open(dir.path(), guest::rom(code)).unwrap();
        assert!(game.run().unwrap());
        for _ in 0..8 {
            let outcome = game.run();
            game.session.finish_drawing();
            if game.session.boot_refused() {
                assert!(matches!(outcome, Ok(false)));
                game.recheck_end(End::Ready, false).unwrap();
                return;
            }
            outcome.unwrap();
        }
        panic!("guest did not reach the loop");
    }

    fn erase_rom(mut code: Vec<u32>, tail: impl IntoIterator<Item = u32>) -> Vec<u8> {
        code.push(0x3c08_a801); // FlashRAM command register
        code.extend(guest::store(0, 0x4b00_0000)); // sector zero
        code.extend(guest::store(0, 0x7800_0000)); // start erase
        code.extend(tail);
        let mut rom = guest::rom(code);
        rom[0x3f] = 0x50;
        rom
    }

    fn erasing(root: &Path, tail: [u32; 4]) -> Game {
        let rom = erase_rom(guest::vi_ntsc(0x2000), tail);
        let mut game = Game::open(root, rom).unwrap();
        game.session
            .reset_with_save(vec![0x31; 128 * 1024].into_boxed_slice())
            .unwrap();
        game.save(true).unwrap();
        game
    }

    #[test]
    fn end_cannot_restart_a_rejected_boot_with_an_erase_in_flight() {
        let dir = tempfile::tempdir().unwrap();
        let rom = erase_rom(Vec::new(), guest::refusal());
        let path = dir
            .path()
            .join(pinch64_host::sha256_hex(&rom))
            .with_extension("sav");
        let original = vec![0x31; 128 * 1024];
        std::fs::write(&path, &original).unwrap();
        let mut game = Game::open(dir.path(), rom.clone()).unwrap();
        assert_eq!(game.run().unwrap_err(), "Boot code rejected the game.");
        assert!(game.session.halted().is_none());
        assert!(game.session.machine().cartridge_save_busy());
        let before = game.session.machine().state_digest();
        let end = game.prepare_end().unwrap();
        assert_eq!(end, End::StoppedWhileWriting);
        assert_eq!(
            game.recheck_end(end, false).unwrap_err(),
            "Boot code rejected the game."
        );
        assert!(game.recheck_end(End::Ready, true).is_err());
        game.recheck_end(end, true).unwrap();
        assert_eq!(game.session.machine().state_digest(), before);
        drop(game);
        assert_eq!(std::fs::read(path).unwrap(), original);
        let reopened = Game::open(dir.path(), rom).unwrap();
        assert_eq!(reopened.session.save(), Some(original.as_slice()));
    }

    #[test]
    fn a_halt_during_programming_cannot_be_resolved_by_resuming_play() {
        let dir = tempfile::tempdir().unwrap();
        // A reserved instruction in its own exception handler.
        let mut game = erasing(
            dir.path(),
            [0x3c08_a000, 0x3409_0005, 0xad09_0180, 0x0000_0005],
        );
        assert!(game.run().is_err());
        assert!(game.session.halted().is_some());
        assert!(game.session.machine().cartridge_save_busy());
        let before = game.session.machine().state_digest();
        assert_eq!(game.prepare_end().unwrap(), End::StoppedWhileWriting);
        assert!(game.recheck_end(End::StoppedWhileWriting, false).is_err());
        assert!(game.recheck_end(End::Ready, true).is_err());
        game.recheck_end(End::StoppedWhileWriting, true).unwrap();
        assert_eq!(game.session.machine().state_digest(), before);
        assert_eq!(
            game.progress.as_ref().unwrap().mounted().unwrap().as_ref(),
            &[0x31; 128 * 1024]
        );
    }

    #[test]
    fn end_and_cancel_recheck_history_even_before_the_first_save() {
        let dir = tempfile::tempdir().unwrap();
        let rom = guest::probe::probe_with_prefix(guest::count_sram(0xc00), true, false, 0);
        let digest = pinch64_host::sha256_hex(&rom);
        let save = dir.path().join(format!("{digest}.sav"));
        let history = save.with_added_extension("previous");
        let mut game = Game::open(dir.path(), rom).unwrap();
        let request = game.prepare_end().unwrap();
        assert_eq!(request, End::Ready);
        let before = game.session.machine().state_digest();
        std::fs::create_dir(&history).unwrap();
        for close in [true, false] {
            assert!(game.recheck_end(request, close).is_err());
            assert_eq!(game.session.machine().state_digest(), before);
            assert!(!save.exists());
            assert!(history.is_dir());
        }

        std::fs::remove_dir(history).unwrap();
        let retry = game.prepare_end().unwrap();
        game.recheck_end(retry, false).unwrap();
        assert_eq!(game.session.machine().state_digest(), before);
        game.run().unwrap();
        // The guest increments the first word of fresh (erased) SRAM.
        assert_eq!(&std::fs::read(save).unwrap()[..4], &[0; 4]);
    }

    #[test]
    fn cancel_can_resume_a_repaired_mount_but_must_recheck_it_first() {
        let dir = tempfile::tempdir().unwrap();
        let rom = guest::probe::probe_with_prefix(guest::count_sram(0xc00), true, false, 0);
        let mut game = Game::open(dir.path(), rom).unwrap();
        game.run().unwrap();
        let request = game.prepare_end().unwrap();
        assert_eq!(request, End::Ready);
        let before = game.ticks();
        let save = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|p| p.extension().unwrap() == "sav")
            .unwrap();
        let hidden = dir.path().join("removed");
        std::fs::rename(&save, &hidden).unwrap();
        for close in [true, false] {
            assert!(game.recheck_end(request, close).is_err());
            assert!(!save.exists());
        }
        std::fs::rename(hidden, save).unwrap();
        let retry = game.prepare_end().unwrap();
        game.recheck_end(retry, false).unwrap();
        assert_eq!(game.ticks(), before);
        game.run().unwrap();
        assert!(game.ticks() > before);
    }

    #[test]
    fn a_lost_window_cannot_resume_or_spin_through_a_guest_write_on_end() {
        let dir = tempfile::tempdir().unwrap();
        let mut game = erasing(dir.path(), [0x3c08_a800, 0x8d0a_0000, 0x1000_fffe, 0]);
        game.pictures = Pictures::start(|_| false).unwrap();
        assert!(game.run().unwrap());
        let before = game.ticks();
        let end = game.prepare_end().unwrap();
        assert_eq!(end, End::StoppedWhileWriting);
        assert!(game.recheck_end(end, false).is_err());
        assert!(game.run().is_err());
        game.recheck_end(end, true).unwrap();
        assert_eq!(game.ticks(), before);
        assert_eq!(game.session.save(), Some(vec![0x31; 128 * 1024].as_slice()));
    }

    #[test]
    fn end_during_flash_erase_keeps_the_machine_and_waits_for_normal_play() {
        let dir = tempfile::tempdir().unwrap();
        // Read status forever.
        let mut game = erasing(dir.path(), [0x3c08_a800, 0x8d0a_0000, 0x1000_fffe, 0]);
        game.run().unwrap();
        game.session.finish_drawing();
        let before = game.session.machine().state_digest();
        assert_eq!(game.prepare_end().unwrap(), End::Writing);
        assert_eq!(game.session.machine().state_digest(), before);
        for _ in 0..25 {
            game.run().unwrap();
            if game.prepare_end().unwrap() == End::Ready {
                let mut expected = vec![0x31; 128 * 1024];
                expected[..16 * 1024].fill(0xff);
                assert_eq!(game.session.save(), Some(expected.as_slice()));
                return;
            }
        }
        panic!("erase did not finish");
    }

    #[test]
    fn rendered_cartridge_samples_a_tap_and_cold_boot_reads_the_previous_save() {
        let dir = tempfile::tempdir().unwrap();
        let rom = guest::probe::probe_with_prefix(guest::count_sram(0xc00), true, false, 0);
        let mut game = Game::open(dir.path(), rom.clone()).unwrap();
        assert!(game.session.controller_pak().is_none());
        assert!(game.session.native_rsp());
        let draw = |game: &mut Game| {
            for _ in 0..32 {
                if game.run().unwrap()
                    && let Some(pictures::Picture::Pixels(frame)) = game.pictures.latest()
                {
                    let [r, g, b, _] = frame.pixel(frame.width / 2, frame.height / 2);
                    if [r >> 3, g >> 3, b >> 3] == [31, 0, 0] {
                        return;
                    }
                }
            }
            panic!("guest fill did not reach VI");
        };
        draw(&mut game);
        assert_eq!(game.session.engine(), Engine::Fast);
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
        for (arrow, x, y) in [
            (0x100, 85, 0),
            (0x200, 171, 0),
            (0x800, 0, 85),
            (0x400, 0, 171),
        ] {
            game.button(arrow, true);
            game.button(arrow, false);
            for expected in [[0, 0, x, y], [0; 4]] {
                game.run().unwrap();
                let (at, bytes) = game.session.machine().last_cartridge_poll(0).unwrap();
                assert!(at.ticks() > last);
                assert_eq!(bytes, expected);
                last = at.ticks();
            }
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
        for pair in swapped.as_chunks_mut::<2>().0 {
            pair.swap(0, 1);
        }
        let mut game = Game::open(dir.path(), swapped).unwrap();
        draw(&mut game);
        assert_eq!(&game.session.save().unwrap()[..4], &1u32.to_be_bytes());
    }
}
