// SPDX-License-Identifier: GPL-3.0-or-later

//! One reader, independent of both the event thread and the session's
//! required waits before it reuses renderer memory.

use super::*;
use pinch64_host::Scanout;

/// A picture that nobody has read yet.
struct Waiting {
    field: u64,
    frame: PendingScanout,
    /// As in [`Frame::wider`].
    wider: bool,
}

#[derive(Default)]
pub(super) struct Pictures {
    pending: Option<Waiting>,
    // Only the single reader can start another read. Replacing the output
    // (including at End) or clearing it revokes the current read's right
    // to publish, even when a new game reuses the same field numbers.
    reading: bool,
    update: FrameUpdate,
    stopped: bool,
}

impl Pictures {
    // One picture can be in the reader or ready for the window. In
    // either case keep just the newest waiting submission. Starting
    // another read before the window pulls could need a third picture
    // or lose every completed frame under a sustained load.
    fn can_start(&self) -> bool {
        !self.reading && self.pending.is_some() && !matches!(self.update, FrameUpdate::Replace(_))
    }

    pub(super) fn cleared() -> Self {
        Self {
            update: FrameUpdate::Clear,
            ..Self::default()
        }
    }

    pub(super) fn clear(&mut self) {
        *self = Self::cleared();
    }

    /// Rewind replaces the point of play but keeps the last shown image
    /// until the new point draws. Do not flash a blank between points.
    pub(super) fn rewind(&mut self) {
        self.pending = None;
        self.reading = false;
        if matches!(self.update, FrameUpdate::Replace(_)) {
            self.update = FrameUpdate::Unchanged;
        }
    }

    pub(super) fn submit(
        &mut self,
        exchange: &Exchange,
        field: u64,
        frame: Option<PendingScanout>,
        wider: bool,
    ) {
        let Some(frame) = frame else {
            self.clear();
            return;
        };
        let waiting = Waiting {
            field,
            frame,
            wider,
        };
        if self.pending.replace(waiting).is_none() && self.can_start() {
            exchange.readback.notify_one();
        }
    }

    pub(super) fn publish(&mut self, field: u64, scanout: Scanout, wider: bool) {
        if scanout.rgba.is_empty() {
            // A dark field.
            self.update = FrameUpdate::Clear;
            return;
        }
        self.update = FrameUpdate::Replace(Frame {
            field,
            width: scanout.width,
            height: scanout.height,
            pixels: scanout.rgba,
            wider,
        });
    }

    pub(super) fn take(&mut self, exchange: &Exchange) -> FrameUpdate {
        let update = std::mem::take(&mut self.update);
        if matches!(update, FrameUpdate::Replace(_)) && self.pending.is_some() {
            exchange.readback.notify_one();
        }
        update
    }
}

impl Exchange {
    fn next_picture(&self) -> Option<Waiting> {
        let mut output = self
            .readback
            .wait_while(self.output.lock().unwrap(), |output| {
                !output.pictures.can_start() && !output.pictures.stopped
            })
            .unwrap();
        let picture = output.pictures.pending.take()?;
        output.pictures.reading = true;
        Some(picture)
    }

    fn read_pictures(
        &self,
        wake: &Wake,
        read: impl Fn(PendingScanout) -> Result<Scanout, RdpError>,
    ) {
        while let Some(Waiting {
            field,
            frame,
            wider,
        }) = self.next_picture()
        {
            // Never wait for the GPU or call the adapter under the output lock.
            let result = read(frame).map_err(|error| {
                // The session also checks the fence and halts on device loss.
                report_error!("read a picture: {error}");
            });
            let mut output = self.output.lock().unwrap();
            if !std::mem::take(&mut output.pictures.reading) {
                continue;
            }
            // Publish even if another field is waiting. A busy reader must
            // still make visible progress when the guest outruns it.
            if let Ok(frame) = result {
                output.pictures.publish(field, frame, wider);
            }
            drop(output);
            wake();
        }
    }
}

impl Player {
    pub(super) fn with_reader(
        wake: impl Fn() + Send + Sync + 'static,
        read: impl Fn(PendingScanout) -> Result<Scanout, RdpError> + Send + 'static,
    ) -> std::io::Result<Self> {
        let wake = Arc::new(wake);
        let session_wake = Arc::clone(&wake);
        let mut player =
            Self::spawn(move |exchange, requests| run(exchange, requests, &*session_wake, None))?;
        let exchange = Arc::clone(&player.exchange);
        player.reader = Some(
            thread::Builder::new()
                .name("pinch64-readback".into())
                .spawn(move || exchange.read_pictures(&*wake, read))?,
        );
        Ok(player)
    }

    // Called after the session has stopped replacing the output, including
    // when it failed. Never require the event loop to drain a notification.
    pub(super) fn stop_reader(&mut self) -> std::io::Result<()> {
        if let Some(reader) = self.reader.take() {
            self.exchange.observation().pictures = Pictures {
                stopped: true,
                ..Pictures::default()
            };
            self.exchange.readback.notify_one();
            reader
                .join()
                .map_err(|_| std::io::Error::other("Picture reader failed."))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(color: u8) -> PendingScanout {
        pinch64_host::Scanout {
            width: 1,
            height: 1,
            rgba: vec![[color, 10, 20, 255]],
        }
        .into()
    }

    // The normal command loop, with a channel in place of a driver wait. No GPU
    // or elapsed-time race is needed. Only the test thread can release a read.
    struct HeldPictures {
        player: Player,
        started: Receiver<()>,
        release: Sender<()>,
        wake: Receiver<()>,
    }

    const TIMEOUT: Duration = Duration::from_secs(5);

    impl HeldPictures {
        fn new() -> Self {
            let (posted, wake) = mpsc::channel();
            let (reading, started) = mpsc::channel();
            let (release, released) = mpsc::channel();
            let player = Player::with_reader(
                move || posted.send(()).unwrap(),
                move |frame| {
                    reading.send(()).unwrap();
                    released.recv_timeout(TIMEOUT).unwrap();
                    frame.finish()
                },
            )
            .unwrap();
            Self {
                player,
                started,
                release,
                wake,
            }
        }

        fn submit(&self, field: u64, color: u8) {
            let exchange = &self.player.exchange;
            let mut out = exchange.observation();
            out.fields = field;
            out.pictures
                .submit(exchange, field, Some(picture(color)), false);
        }

        fn notified(&mut self) -> Observation {
            self.wake.recv_timeout(TIMEOUT).unwrap();
            self.player.observe(false)
        }
    }

    #[test]
    fn a_held_picture_allows_pause_and_end_and_cannot_publish_into_another_game() {
        let mut test = HeldPictures::new();
        {
            let mut out = test.player.exchange.observation();
            out.phase = Phase::Playing;
            out.hold = Some(Hold::default());
        }
        test.submit(1, 10);
        test.started.recv_timeout(TIMEOUT).unwrap();
        assert!(matches!(
            test.player.observe(false).frame,
            FrameUpdate::Unchanged
        ));
        assert!(test.player.request(Action::Pause));
        assert_eq!(test.notified().phase, Phase::Paused);
        assert!(test.player.request(Action::Return {
            discard_programming: false
        }));
        assert_eq!(test.notified().phase, Phase::Home);

        // Even the timeline and field numbers match the old game.
        test.player.exchange.observation().phase = Phase::Paused;
        test.submit(1, 20);
        test.release.send(()).unwrap();
        test.started.recv_timeout(TIMEOUT).unwrap();
        assert!(test.wake.try_recv().is_err());
        assert!(matches!(
            test.player.observe(false).frame,
            FrameUpdate::Unchanged
        ));
        test.release.send(()).unwrap();
        let FrameUpdate::Replace(frame) = test.notified().frame else {
            panic!("new game's image missing");
        };
        assert_eq!(frame.pixels, [[20, 10, 20, 255]]);
        test.player.finish().unwrap();
    }

    #[test]
    fn each_picture_keeps_the_shape_it_was_drawn_for() {
        let mut test = HeldPictures::new();
        test.player.exchange.observation().phase = Phase::Playing;
        // The next field can change the shape while one is being read.
        for (field, wider) in [(1, false), (2, true)] {
            let exchange = &test.player.exchange;
            let frame = Some(picture(10));
            let mut out = exchange.observation();
            out.pictures.submit(exchange, field, frame, wider);
            drop(out);
            if field == 1 {
                test.started.recv_timeout(TIMEOUT).unwrap();
            }
        }
        for (field, wider) in [(1, false), (2, true)] {
            if field == 2 {
                test.started.recv_timeout(TIMEOUT).unwrap();
            }
            test.release.send(()).unwrap();
            let FrameUpdate::Replace(frame) = test.notified().frame else {
                panic!("picture {field} missing");
            };
            assert_eq!((frame.field, frame.wider), (field, wider));
        }
        test.player.finish().unwrap();
    }

    #[test]
    fn interrupted_delivery_cancels_the_read_and_its_replacement() {
        let session =
            CartridgeSession::boot(crate::guest::probe::probe(false, false), None).unwrap();
        enum Change {
            Dark,
            Restore,
            Rewind,
        }
        for change in [Change::Dark, Change::Restore, Change::Rewind] {
            let mut test = HeldPictures::new();
            test.player.exchange.observation().phase = Phase::Paused;
            test.submit(1, 10);
            test.started.recv_timeout(TIMEOUT).unwrap();
            test.submit(2, 20);
            {
                let exchange = &test.player.exchange;
                let mut out = exchange.observation();
                match change {
                    Change::Dark => out.pictures.submit(exchange, 3, None, false),
                    Change::Restore => out.retire_frame(&session),
                    Change::Rewind => out.pictures.rewind(),
                }
            }
            test.submit(4, 40);
            test.release.send(()).unwrap();
            test.started.recv_timeout(TIMEOUT).unwrap();
            let before = test.player.observe(false).frame;
            if matches!(change, Change::Rewind) {
                assert!(matches!(before, FrameUpdate::Unchanged));
            } else {
                assert!(matches!(before, FrameUpdate::Clear));
            }
            assert!(matches!(
                test.player.observe(false).frame,
                FrameUpdate::Unchanged
            ));
            test.release.send(()).unwrap();
            let FrameUpdate::Replace(frame) = test.notified().frame else {
                panic!("new picture missing");
            };
            assert_eq!(frame.field, 4);
            assert_eq!(frame.pixels[0][0], 40);
            test.player.finish().unwrap();
        }
    }

    #[test]
    fn a_picture_that_turns_out_dark_clears_the_window_in_its_turn() {
        let mut test = HeldPictures::new();
        test.player.exchange.observation().phase = Phase::Paused;
        test.submit(1, 10);
        test.started.recv_timeout(TIMEOUT).unwrap();
        {
            let exchange = &test.player.exchange;
            let dark = pinch64_host::Scanout {
                width: 0,
                height: 0,
                rgba: Vec::new(),
            };
            exchange
                .observation()
                .pictures
                .submit(exchange, 2, Some(dark.into()), false);
        }
        test.release.send(()).unwrap();
        let FrameUpdate::Replace(frame) = test.notified().frame else {
            panic!("the first picture is missing");
        };
        assert_eq!(frame.field, 1);
        test.started.recv_timeout(TIMEOUT).unwrap();
        test.release.send(()).unwrap();
        assert!(matches!(test.notified().frame, FrameUpdate::Clear));
        test.player.finish().unwrap();
    }

    #[test]
    fn shutdown_joins_a_held_read_even_without_another_observation() {
        let test = HeldPictures::new();
        test.submit(1, 10);
        test.started.recv_timeout(TIMEOUT).unwrap();
        test.submit(2, 20);
        // Keep the first read blocked until shutdown has revoked both pictures.
        // The reader cannot be waiting on the condition while it is in read().
        let exchange = Arc::clone(&test.player.exchange);
        let driver = thread::spawn(move || {
            let (output, _) = exchange
                .readback
                .wait_timeout_while(exchange.observation(), TIMEOUT, |out| !out.pictures.stopped)
                .unwrap();
            assert!(output.pictures.stopped);
            drop(output);
            test.release.send(()).unwrap();
        });
        test.player.finish().unwrap();
        driver.join().unwrap();
        assert_eq!(test.wake.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert_eq!(
            test.started.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        );
    }

    #[test]
    fn shutdown_needs_no_observer_to_take_a_completed_picture() {
        let test = HeldPictures::new();
        test.submit(1, 10);
        test.started.recv_timeout(TIMEOUT).unwrap();
        test.submit(2, 20);
        test.release.send(()).unwrap();
        test.wake.recv_timeout(TIMEOUT).unwrap();
        test.player.finish().unwrap();
        assert_eq!(
            test.started.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        );
    }

    #[test]
    fn a_later_submission_does_not_erase_the_completion_that_woke_the_window() {
        let mut test = HeldPictures::new();
        test.player.exchange.observation().phase = Phase::Paused;
        test.submit(1, 10);
        test.started.recv_timeout(TIMEOUT).unwrap();
        for field in 2..=25 {
            test.submit(field, field as u8);
        }
        test.release.send(()).unwrap();
        test.wake.recv_timeout(TIMEOUT).unwrap();
        // Field 1 is ready, 25 is waiting. A faster producer can now
        // replace 25 without consuming the result of 1 or adding a slot.
        {
            let out = test.player.exchange.observation();
            assert!(!out.pictures.can_start());
            assert_eq!(out.pictures.pending.as_ref().unwrap().field, 25);
        }
        for field in 26..=50 {
            test.submit(field, field as u8);
        }
        let view = test.player.observe(false);
        let FrameUpdate::Replace(first) = view.frame else {
            panic!("completed picture disappeared before observation");
        };
        assert_eq!(first.field, 1);
        assert_eq!(view.revision.field, 50);
        test.started.recv_timeout(TIMEOUT).unwrap();
        test.release.send(()).unwrap();
        let FrameUpdate::Replace(last) = test.notified().frame else {
            panic!("replacement missing");
        };
        assert_eq!(last.field, 50);
        assert_eq!(last.pixels[0][0], 50);
        test.player.finish().unwrap();
    }

    #[test]
    fn a_read_error_leaves_the_image_alone_and_a_reader_panic_fails_shutdown() {
        let (posted, wake) = mpsc::channel();
        let (failing, failed) = mpsc::channel();
        let mut player = Player::with_reader(
            move || posted.send(()).unwrap(),
            move |frame| match frame.finish()?.rgba[0][0] {
                1 => Err(RdpError::Internal),
                _ => {
                    failing.send(()).unwrap();
                    panic!("reader failed")
                }
            },
        )
        .unwrap();
        let exchange = Arc::clone(&player.exchange);
        exchange
            .observation()
            .pictures
            .submit(&exchange, 1, Some(picture(1)), false);
        wake.recv_timeout(TIMEOUT).unwrap();
        assert!(matches!(
            player.observe(false).frame,
            FrameUpdate::Unchanged
        ));
        exchange
            .observation()
            .pictures
            .submit(&exchange, 2, Some(picture(2)), false);
        failed.recv_timeout(TIMEOUT).unwrap();
        assert!(player.finish().is_err());
    }
}
