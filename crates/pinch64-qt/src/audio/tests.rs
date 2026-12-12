// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

fn batch() -> AudioBatch {
    AudioBatch {
        clock_hz: 48_000,
        clocks_per_sample: 1,
        samples: vec![[100, -100]; 4],
        incomplete: false,
    }
}

fn available_buffer() -> AudioBuffer {
    let buffer = AudioBuffer::default();
    buffer.available.store(true, Ordering::Relaxed);
    buffer
}

#[test]
fn stall_detection_requires_pending_audio_without_a_pull() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    let mut output = Vec::new();
    assert!(!buffer.playback_stalled());
    mixer.deliver(&buffer, &[batch()]);
    assert!(!buffer.playback_stalled());
    buffer.pull(&mut buffer.queue.lock().unwrap(), 1, &mut output);
    assert!(
        !buffer.playback_stalled(),
        "a positive request made progress"
    );
    mixer.deliver(&buffer, &[]);
    mixer.deliver(&buffer, &[batch()]);
    assert!(!buffer.playback_stalled(), "new interval after silence");
    mixer.clear(&buffer);
    mixer.deliver(&buffer, &[batch()]);
    assert!(!buffer.playback_stalled(), "new interval after pause");
    buffer.pull(&mut buffer.queue.lock().unwrap(), 0, &mut output);
    assert!(buffer.playback_stalled(), "zero demand left PCM untouched");
    buffer.pull(&mut buffer.queue.lock().unwrap(), 65536, &mut output);
    assert!(!buffer.playback_stalled());
    assert!(!buffer.playback_stalled(), "drained queue");
}

#[test]
fn dry_restart_requires_continuous_playback() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    let batches = [batch()];

    mixer.deliver(&buffer, &batches);
    assert_eq!(mixer.health.dry_restarts, 0);

    // The device callback consumed the queue while the guest was active.
    buffer.queue.lock().unwrap().frames.clear();
    mixer.deliver(&buffer, &batches);
    assert_eq!(mixer.health.dry_restarts, 1);

    mixer.clear(&buffer);
    mixer.deliver(&buffer, &batches);
    assert_eq!(mixer.health.dry_restarts, 1, "resume after pause");

    mixer.deliver(&buffer, &[]);
    buffer.queue.lock().unwrap().frames.clear();
    mixer.deliver(&buffer, &batches);
    assert_eq!(mixer.health.dry_restarts, 1, "return after a guest gap");

    // The device can reopen before the mixer observes it unavailable.
    buffer.clear();
    mixer.deliver(&buffer, &batches);
    assert_eq!(mixer.health.dry_restarts, 1, "resume after device reopen");
    assert_eq!(mixer.health.batches, 5);
}

#[test]
fn unavailable_device_counts_each_batch_and_resets_playback() {
    let buffer = AudioBuffer::default();
    let mut mixer = Mixer::default();
    let batches = [batch(), batch()];

    mixer.deliver(&buffer, &[]);
    assert_eq!(mixer.health.unavailable_batches, 0);

    buffer.available.store(true, Ordering::Relaxed);
    mixer.deliver(&buffer, &batches[..1]);
    buffer.queue.lock().unwrap().frames.clear();
    buffer.available.store(false, Ordering::Relaxed);
    mixer.deliver(&buffer, &batches);
    assert_eq!(mixer.health.unavailable_batches, 2);
    assert!(buffer.queue.lock().unwrap().frames.is_empty());

    buffer.available.store(true, Ordering::Relaxed);
    mixer.deliver(&buffer, &batches);
    assert_eq!(mixer.health.dry_restarts, 0);
    assert_eq!(mixer.health.batches, 3);
    assert_eq!(mixer.health.unavailable_batches, 2);
}

#[test]
fn queue_limit_counts_only_frames_that_do_not_fit() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    let batches = [batch()];
    let capacity = Sound::MAX_QUEUE as usize;

    // At the target, equal source and output rates leave zero fractional phase.
    buffer
        .queue
        .lock()
        .unwrap()
        .frames
        .resize(Sound::TARGET_QUEUE as usize, [0, 0]);
    mixer.deliver(&buffer, &batches);
    assert_eq!(mixer.health.dropped_frames, 0);

    // The 0.5% slowdown still emits four frames here, and only two fit.
    buffer
        .queue
        .lock()
        .unwrap()
        .frames
        .resize(capacity - 2, [0, 0]);
    mixer.deliver(&buffer, &batches);
    assert_eq!(buffer.queue.lock().unwrap().frames.len(), capacity);
    assert_eq!(mixer.health.peak_frames, u64::from(Sound::MAX_QUEUE));
    assert_eq!(mixer.health.dropped_frames, 2);
}

// Run inside the player's serialized SDL ownership test.
impl DeviceOutput {
    pub(crate) fn check_init_retry(&mut self, sdl: &Sdl) {
        assert!(self.subsystem.is_none());
        self.retry_at = Instant::now();
        let before = Instant::now();
        self.poll(sdl, before);
        assert!(self.subsystem.is_none());
        let deadline = self.retry_at;
        assert!(deadline >= before + Duration::from_secs(1));
        assert!(deadline <= Instant::now() + Duration::from_secs(1));
        #[cfg(target_os = "linux")]
        let deadline = {
            // Initialization succeeds, but a directory cannot take PCM.
            // Retaining this fallback would prevent switching to dummy.
            for (name, value) in [
                ("SDL_AUDIO_DISK_OUTPUT_FILE", "."),
                ("SDL_AUDIO_DRIVER", "disk"),
            ] {
                assert!(sdl3::hint::set_with_priority(
                    name,
                    value,
                    &sdl3::hint::Hint::Override
                ));
            }
            self.subsystem = Some(sdl.audio().unwrap());
            assert_eq!(
                self.subsystem.as_ref().unwrap().current_audio_driver(),
                "disk"
            );
            self.poll(sdl, deadline);
            assert!(self.subsystem.is_none());
            assert!(!self.buffer.available());
            self.retry_at
        };
        assert!(sdl3::hint::set_with_priority(
            "SDL_AUDIO_DRIVER",
            "dummy",
            &sdl3::hint::Hint::Override,
        ));
        self.poll(sdl, deadline - Duration::from_millis(1));
        assert!(self.subsystem.is_none());
        self.poll(sdl, deadline);
        assert!(self.subsystem.is_some());
    }

    pub(crate) fn check_migration_deadline(&mut self, sdl: &Sdl) {
        // Exercise the deferred decision with dummy SDL's real physical
        // device and an invalid ID standing in for a retired endpoint.
        let audio = self.subsystem.as_ref().unwrap();
        let live = audio.audio_playback_device_ids().unwrap()[0].id();
        let deadline = Instant::now() + Duration::from_secs(1);
        self.retry_at = deadline + Duration::from_secs(1);
        self.pulse_removal = Some((SDL_AudioDeviceID(0), deadline));
        self.poll(sdl, deadline);
        assert!(self.pulse_removal.is_none());
        assert!(self.buffer.available());

        self.pulse_removal = Some((live, deadline));
        self.poll(sdl, deadline - Duration::from_millis(1));
        assert!(self.buffer.available());
        self.poll(sdl, deadline);
        assert!(self.pulse_removal.is_none());
        assert!(!self.buffer.available());
        assert!(self.stream.is_none());
        self.poll(sdl, self.retry_at);
        assert!(self.buffer.available());
    }

    pub(crate) fn check_stalled_playback(&mut self, sdl: &Sdl) {
        // Simulate the PipeWire driver no longer calling SDL after a
        // previously successful open. Use synthetic poll times, no sleeps.
        let stream = &self.stream.as_ref().unwrap().0;
        stream.pause().unwrap();
        let original = stream.device_id().unwrap();
        Mixer::default().deliver(&self.buffer, &[batch()]);
        let first = self.retry_at;
        self.pipewire_check = Some(first);
        self.poll(sdl, first);
        self.poll(sdl, first + Duration::from_millis(999));
        assert_eq!(self.stream.as_ref().unwrap().0.device_id(), Some(original));
        self.poll(sdl, first + Duration::from_secs(1));
        assert!(self.buffer.available());
        assert_ne!(self.stream.as_ref().unwrap().0.device_id(), Some(original));
        assert!(self.pipewire_check.is_none(), "reopened with dummy");
        assert!(self.buffer.queue.lock().unwrap().frames.is_empty());
    }

    pub(crate) fn check_write_failure(&mut self, sdl: &Sdl) {
        let stream = &self.stream.as_ref().unwrap().0;
        stream.pause().unwrap();
        let source: sdl3::sys::audio::SDL_AudioSpec = AudioSpec {
            freq: Some(OUTPUT_RATE as i32),
            channels: Some(3),
            format: Some(AudioFormat::s16_sys()),
        }
        .into();
        // The paused stream is live. Change only its input format so
        // SDL rejects one four-byte stereo frame as a partial frame.
        assert!(unsafe {
            sdl3::sys::audio::SDL_SetAudioStreamFormat(stream.raw(), &source, std::ptr::null())
        });
        self.buffer.queue.lock().unwrap().frames.push_back([1, -1]);
        stream.resume().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.buffer.available() {
            assert!(Instant::now() < deadline, "no SDL callback failure");
            std::thread::sleep(Duration::from_millis(2));
        }
        self.buffer.queue.lock().unwrap().frames.push_back([2, -2]);
        self.poll(sdl, self.retry_at - Duration::from_millis(1));
        assert!(self.stream.is_none());
        let queue = self.buffer.queue.lock().unwrap();
        assert!(queue.reset && queue.frames.is_empty());
        drop(queue);
        self.retry_at = Instant::now();
    }
}

#[test]
fn pull_reserve_tracks_demand_before_a_shortage_and_clears_on_refill() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    let mut output = Vec::new();
    let mut pull = |request| {
        buffer.pull(&mut buffer.queue.lock().unwrap(), request, &mut output);
        output.len()
    };

    assert_eq!(pull(3), 0); // not yet producing
    mixer.deliver(&buffer, &[batch()]);
    buffer.queue.lock().unwrap().frames.truncate(12);
    assert_eq!(pull(6), 6);
    assert!(!buffer.low_reserve(), "exactly one more pull");
    assert_eq!(pull(4), 4);
    assert!(buffer.low_reserve(), "two frames remain after a full pull");
    assert_eq!(pull(0), 0);
    assert!(buffer.low_reserve());
    assert_eq!(pull(5), 2);
    mixer.deliver(&buffer, &[batch()]);
    assert!(!buffer.low_reserve());
    let health = mixer.health.pulls;
    assert_eq!(health.requests, 3);
    assert_eq!(health.low_after_pull, 2);
    assert_eq!(health.short_pulls, 1);
    assert_eq!(health.missing_frames, 3);

    for end in 0..3 {
        mixer.deliver(&buffer, &[batch()]);
        pull(13000);
        assert!(buffer.low_reserve());
        match end {
            0 => mixer.deliver(&buffer, &[]),
            1 => buffer.clear(),
            _ => mixer.clear(&buffer),
        }
        assert!(!buffer.low_reserve());
        pull(1);
        assert!(!buffer.low_reserve());
    }
    assert_eq!(mixer.health.pulls.requests, 6);
    buffer.begin_session();
    assert_eq!(buffer.queue.lock().unwrap().pulls.requests, 0);
}
