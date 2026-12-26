// SPDX-License-Identifier: GPL-3.0-or-later

//! One reader, independent of both the event thread and the session's
//! required waits before it reuses renderer memory.

use super::*;
use pinch64_host::Scanout;

#[derive(Default)]
pub(super) struct Pictures {
    pending: Option<(u64, PendingScanout)>,
    // Only the single reader can start another read. Replacing the output
    // (including at End) or clearing it revokes the current read's right
    // to publish, even when a new game reuses the same field numbers.
    reading: bool,
    update: FrameUpdate,
    stopped: bool,
}

impl Pictures {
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
    ) {
        let Some(frame) = frame else {
            self.clear();
            return;
        };
        // At most two pictures total: one being read or already completed,
        // plus the latest replacement. Keep a clear until new pixels arrive.
        if self.reading && matches!(self.update, FrameUpdate::Replace(_)) {
            self.update = FrameUpdate::Unchanged;
        }
        self.pending = Some((field, frame));
        exchange.picture_submitted.notify_one();
    }

    pub(super) fn publish(&mut self, field: u64, scanout: Scanout) {
        self.update = FrameUpdate::Replace(Frame {
            field,
            width: scanout.width,
            height: scanout.height,
            pixels: scanout.rgba,
        });
    }

    pub(super) fn take(&mut self) -> FrameUpdate {
        std::mem::take(&mut self.update)
    }
}

impl Exchange {
    fn next_picture(&self) -> Option<(u64, PendingScanout)> {
        let mut output = self
            .picture_submitted
            .wait_while(self.output.lock().unwrap(), |output| {
                output.pictures.pending.is_none() && !output.pictures.stopped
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
        while let Some((field, frame)) = self.next_picture() {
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
                output.pictures.publish(field, frame);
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
            self.exchange.picture_submitted.notify_one();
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
            out.pictures.submit(exchange, field, Some(picture(color)));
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
                    Change::Dark => out.pictures.submit(exchange, 3, None),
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
                .picture_submitted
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
    fn a_busy_reader_delivers_in_order_and_only_reads_the_latest_replacement() {
        let mut test = HeldPictures::new();
        test.player.exchange.observation().phase = Phase::Paused;
        test.submit(1, 10);
        test.started.recv_timeout(TIMEOUT).unwrap();
        for field in 2..=50 {
            test.submit(field, field as u8);
        }
        test.release.send(()).unwrap();
        test.started.recv_timeout(TIMEOUT).unwrap();
        let view = test.notified();
        assert_eq!(view.revision.field, 50);
        let FrameUpdate::Replace(first) = view.frame else {
            panic!("completed picture missing");
        };
        assert_eq!(first.field, 1);
        test.release.send(()).unwrap();
        let FrameUpdate::Replace(last) = test.notified().frame else {
            panic!("latest picture missing");
        };
        assert_eq!(last.field, 50);
        assert_eq!(last.pixels[0][0], 50);
        test.player.finish().unwrap();
    }
}
