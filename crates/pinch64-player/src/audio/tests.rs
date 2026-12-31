// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

const PCM: [i16; 2] = [100, -100];

fn batch(frames: usize) -> AudioBatch {
    AudioBatch {
        clock_hz: 48_000,
        clocks_per_sample: 1,
        samples: vec![PCM; frames],
        incomplete: false,
    }
}

fn available_buffer() -> AudioBuffer {
    let buffer = AudioBuffer::default();
    buffer.available.store(true, Ordering::Relaxed);
    buffer
}

fn pull_frames(buffer: &AudioBuffer, requested: usize) -> Vec<[i16; 2]> {
    let mut output = Vec::new();
    buffer.pull(&mut buffer.queue.lock().unwrap(), requested, &mut output);
    output
}

#[test]
fn full_pull_with_low_reserve_does_not_interrupt_pcm() {
    let batches = [batch(64)];
    for remaining in 0..=16 {
        let buffer = available_buffer();
        let mut mixer = Mixer::default();
        mixer.deliver(&buffer, &batches);
        let queued = buffer.queue.lock().unwrap().frames.len();
        let requested = queued - remaining;
        assert_eq!(pull_frames(&buffer, requested).len(), requested);

        mixer.deliver(&buffer, &batches);

        assert_eq!(mixer.health.dry_restarts, u64::from(remaining < 16));
        assert_eq!(mixer.health.recovery_silence_frames, 0);
        let pulls = buffer.snapshot().pulls;
        assert_eq!(pulls.requests, 1);
        assert_eq!(pulls.low_after_pull, 1);
        assert_eq!(pulls.short_pulls, 0);
        assert_eq!(pulls.missing_frames, 0);
        assert_eq!(pulls.first_short_pull, None);
        assert_eq!(
            pull_frames(&buffer, remaining + 16),
            vec![PCM; remaining + 16],
            "{remaining} frames remained after the first pull"
        );
    }
}

#[test]
fn short_pull_reprimes_once_before_resuming_pcm() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    let batches = [batch(64)];
    mixer.deliver(&buffer, &batches);
    let queued = buffer.queue.lock().unwrap().frames.len();
    assert_eq!(pull_frames(&buffer, queued + 3).len(), queued);
    assert!(pull_frames(&buffer, 7).is_empty());
    assert_eq!(mixer.health.recovery_silence_frames, 0);

    mixer.deliver(&buffer, &batches);

    let target = Sound::TARGET_QUEUE as usize;
    assert_eq!(pull_frames(&buffer, target), vec![[0, 0]; target]);
    let queued = buffer.queue.lock().unwrap().frames.len();
    assert!(queued > 0);
    assert_eq!(pull_frames(&buffer, queued), vec![PCM; queued]);

    mixer.deliver(&buffer, &batches);

    assert_eq!(mixer.health.batches, 3);
    assert_eq!(mixer.health.dry_restarts, 2);
    assert_eq!(mixer.health.startup_silence_frames, target as u64);
    assert_eq!(mixer.health.recovery_silence_frames, target as u64);
    let pulls = buffer.snapshot().pulls;
    assert_eq!(pulls.requests, 4);
    assert_eq!(pulls.low_after_pull, 4);
    assert_eq!(pulls.short_pulls, 2);
    assert_eq!(pulls.missing_frames, 10);
    assert_eq!(pull_frames(&buffer, 16), vec![PCM; 16]);
    assert_eq!(buffer.snapshot().pulls.requests, 5);

    let left = buffer.snapshot().queued_frames as usize;
    assert_eq!(pull_frames(&buffer, left + 1).len(), left);
    mixer.deliver(&buffer, &batches);
    assert_eq!(pull_frames(&buffer, target), vec![[0, 0]; target]);
    assert_eq!(mixer.health.recovery_silence_frames, 2 * target as u64);
}

#[test]
fn gap_with_playable_tail_counts_only_the_added_startup_silence() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    mixer.deliver(&buffer, &[batch(64)]);
    let remaining = 19;
    let queued = buffer.snapshot().queued_frames as usize;
    pull_frames(&buffer, queued - remaining);
    mixer.deliver(&buffer, &[]);

    let mut quiet = batch(64);
    quiet.samples.fill([0, 0]);
    mixer.deliver(&buffer, &[quiet]);

    let target = Sound::TARGET_QUEUE as usize;
    assert_eq!(pull_frames(&buffer, remaining), vec![PCM; remaining]);
    assert_eq!(
        pull_frames(&buffer, target - remaining),
        vec![[0, 0]; target - remaining]
    );
    assert_eq!(pull_frames(&buffer, 16), vec![[0, 0]; 16]);
    assert_eq!(
        mixer.health.startup_silence_frames,
        (2 * target - remaining) as u64
    );
    assert_eq!(mixer.health.recovery_silence_frames, 0);
}

#[test]
fn dry_restart_requires_continuous_playback() {
    let batches = [batch(64)];
    type Finish = fn(&mut Mixer, &AudioBuffer);
    let intervals: [(_, Finish); 3] = [
        ("pause", Mixer::clear),
        ("guest gap", |mixer, buffer| mixer.deliver(buffer, &[])),
        ("device reopen", |_, buffer| buffer.clear()),
    ];
    for (reason, finish) in intervals {
        let buffer = available_buffer();
        let mut mixer = Mixer::default();
        buffer.begin_paced_request();
        mixer.deliver(&buffer, &batches);
        buffer.finish_paced_request(1);
        let queued = buffer.queue.lock().unwrap().frames.len();
        assert_eq!(pull_frames(&buffer, queued + 1).len(), queued);

        finish(&mut mixer, &buffer);
        assert!(pull_frames(&buffer, 1).is_empty());
        let pulls = buffer.snapshot().pulls;
        assert_eq!(pulls.requests, 1);
        assert_eq!(pulls.short_pulls, 1);
        assert_eq!(pulls.missing_frames, 1);
        let first = pulls.first_short_pull.unwrap();
        assert_eq!((first.pull, first.worker_request), (1, 1));
        assert!(!first.during_request);
        mixer.deliver(&buffer, &batches);

        let target = Sound::TARGET_QUEUE as usize;
        assert_eq!(pull_frames(&buffer, target), vec![[0, 0]; target]);
        // Allow the resampler to warm up, but reject a second reserve.
        assert_eq!(&pull_frames(&buffer, 16)[8..], &[PCM; 8], "{reason}");
        assert_eq!(mixer.health.batches, 2);
        assert_eq!(mixer.health.dry_restarts, 0, "resume after {reason}");
        assert_eq!(mixer.health.startup_silence_frames, 2 * target as u64);
        assert_eq!(mixer.health.recovery_silence_frames, 0);
        let resumed = buffer.snapshot().pulls;
        assert_eq!(resumed.requests, 3);
        assert_eq!(resumed.short_pulls, 1);
        assert_eq!(resumed.missing_frames, 1);
        assert_eq!(resumed.first_short_pull, Some(first), "{reason}");
    }
}

#[test]
fn unavailable_device_counts_each_batch_and_resets_playback() {
    let buffer = AudioBuffer::default();
    let mut mixer = Mixer::default();
    let batches = [batch(4), batch(4)];

    mixer.deliver(&buffer, &[]);
    assert_eq!(mixer.health.unavailable_batches, 0);

    buffer.available.store(true, Ordering::Relaxed);
    mixer.deliver(&buffer, &batches[..1]);
    buffer.queue.lock().unwrap().frames.clear();
    buffer.available.store(false, Ordering::Relaxed);
    mixer.deliver(&buffer, &batches);
    assert_eq!(mixer.health.unavailable_batches, 2);
    assert_eq!(
        mixer.health.startup_silence_frames,
        u64::from(Sound::TARGET_QUEUE)
    );
    assert!(buffer.queue.lock().unwrap().frames.is_empty());

    buffer.available.store(true, Ordering::Relaxed);
    mixer.deliver(&buffer, &batches);
    assert_eq!(mixer.health.dry_restarts, 0);
    assert_eq!(mixer.health.batches, 3);
    assert_eq!(mixer.health.unavailable_batches, 2);
}

#[test]
fn interrupted_delivery_does_not_count_sound_that_never_reached_the_queue() {
    // A device can reopen, or a callback can drain the remaining PCM
    // and fail its write, while the worker converts the next batch.
    let interruptions: [fn(&AudioBuffer); 2] = [AudioBuffer::clear, |buffer| {
        assert_eq!(pull_frames(buffer, 64).len(), 64);
        buffer.available.store(false, Ordering::Relaxed);
    }];
    for interrupt in interruptions {
        let buffer = available_buffer();
        let mut mixer = Mixer::default();
        let batches = [batch(800)];
        mixer.deliver(&buffer, &batches);

        // Twice, leave too little sound for the next pull. Only the first
        // lengthened batch reaches the queue.
        let leave_low = || {
            let queued = buffer.snapshot().queued_frames as usize;
            pull_frames(&buffer, queued - 64);
        };
        leave_low();
        mixer.deliver(&buffer, &batches);
        let repeated = mixer.health.repeated_frames;
        assert!(repeated > 0);
        leave_low();
        mixer.before_enqueue = Some(interrupt);
        mixer.deliver(&buffer, &batches);

        assert_eq!(buffer.snapshot().queued_frames, 0);
        assert_eq!(mixer.health.batches, 2);
        assert_eq!(mixer.health.unavailable_batches, 1);
        assert_eq!(mixer.health.repeated_frames, repeated);
    }
}

#[test]
fn a_repaid_lag_keeps_the_target_and_latest_pull_of_newest_pcm() {
    let buffer = available_buffer();
    let mixer = Mixer::default();
    let target = Sound::TARGET_QUEUE as usize;
    let mut queue = buffer.queue.lock().unwrap();
    queue.last_request = 480;
    queue.frames.extend((0..9_000).map(|i| [i as i16, 0]));
    drop(queue);
    mixer.cap_backlog(&buffer);
    let queue = buffer.queue.lock().unwrap();
    // The join can leave up to 20 ms more.
    let kept = queue.frames.len();
    assert!(
        (target + 480..=target + 480 + 960).contains(&kept),
        "{kept}"
    );
    let newest = (9_000 - kept as i16 + 384..9_000).map(|i| [i, 0]);
    assert!(queue.frames.iter().skip(384).copied().eq(newest));
    assert_eq!(queue.pulls.trimmed_frames, (9_000 - kept) as u64);
    drop(queue);
    // With less than 20 ms above the reserve nothing is dropped.
    let few = target + 480 + 959;
    buffer.queue.lock().unwrap().frames.resize(few, [0, 0]);
    mixer.cap_backlog(&buffer);
    let after = buffer.snapshot();
    assert_eq!(after.queued_frames, few as u64);
    assert_eq!(after.pulls.trimmed_frames, (9_000 - kept) as u64);
}

#[test]
fn queue_limit_counts_only_frames_that_do_not_fit() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    let batches = [batch(4)];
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
    let frames = pull_frames(&buffer, capacity);
    assert_eq!(&frames[capacity - 4..], &mixer.output);
    assert_eq!(buffer.snapshot().pulls.trimmed_frames, 0);
}

#[test]
fn stalled_device_resumes_with_the_latest_request_and_reserve() {
    let target = Sound::TARGET_QUEUE as usize;
    let capacity = Sound::MAX_QUEUE as usize;
    for requested in [
        32,
        512,
        target,
        7_199,
        7_200,
        capacity - 1,
        capacity,
        capacity + 3,
    ] {
        let buffer = available_buffer();
        let mut mixer = Mixer::default();
        // The device opens before its first callback. Keep a chronological
        // record of the converter's stereo output, independent of the queue.
        let mut converted = Vec::new();
        for step in 1..=24 {
            let mut field = batch(800);
            field.samples.fill([step, -step]);
            mixer.deliver(&buffer, &[field]);
            converted.extend_from_slice(&mixer.output);
        }
        assert!(converted.len() > capacity + target);
        assert_eq!(
            mixer.health.dropped_frames,
            (converted.len() - capacity) as u64
        );
        assert_eq!(mixer.health.startup_silence_frames, target as u64);
        assert!(pull_frames(&buffer, 0).is_empty());
        assert_eq!(buffer.snapshot().queued_frames, capacity as u64);

        // Leave up to 100 ms of stereo frames after the actual pull.
        let retained = (requested + 4_800).min(capacity);
        let expected = &converted[converted.len() - retained..];
        let got = pull_frames(&buffer, requested);
        let supplied = requested.min(capacity);
        assert_eq!(got.len(), supplied);
        assert_eq!(got.first(), expected.first(), "request of {requested}");
        assert!(got == expected[..supplied]);
        let after = buffer.snapshot();
        assert_eq!(after.queued_frames, (retained - supplied) as u64);
        assert_eq!(after.pulls.requests, 1);
        assert_eq!(after.pulls.trimmed_frames, (capacity - retained) as u64);
        assert_eq!(after.pulls.missing_frames, (requested - supplied) as u64);
        assert!(pull_frames(&buffer, retained - supplied) == expected[supplied..]);
    }
}

#[test]
fn backlog_trim_requires_a_full_reserve_dropped_between_pulls() {
    let target = Sound::TARGET_QUEUE as usize;
    let capacity = Sound::MAX_QUEUE as usize;
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    // Two smaller overflows, separated by real demand, must not combine.
    for _ in 0..2 {
        buffer.queue.lock().unwrap().frames.resize(capacity, PCM);
        mixer.deliver(&buffer, &[batch(target - 1)]);
        assert!(mixer.output.len() < target);
        assert_eq!(pull_frames(&buffer, 1), vec![PCM]);
        assert_eq!(buffer.snapshot().queued_frames, (capacity - 1) as u64);
        assert_eq!(buffer.snapshot().pulls.trimmed_frames, 0);
    }
    assert!(mixer.health.dropped_frames > target as u64);

    // At the target with a fresh resampler the ratio is exactly one.
    // Adding a whole queue displaces exactly the original reserve.
    mixer.clear(&buffer);
    buffer.queue.lock().unwrap().frames.resize(target, PCM);
    let drops = mixer.health.dropped_frames;
    mixer.deliver(&buffer, &[batch(capacity)]);
    assert_eq!(mixer.health.dropped_frames - drops, target as u64);

    // Even if the guest goes silent, SDL still consumes the queue's tail.
    mixer.deliver(&buffer, &[]);
    assert_eq!(pull_frames(&buffer, 1).len(), 1);
    let after = buffer.snapshot();
    assert_eq!(after.queued_frames, 4_800);
    assert_eq!(after.pulls.trimmed_frames, 7_199);
    assert_eq!(after.pulls.requests, 2);
    assert!(!buffer.low_reserve());
    buffer.clear();
    assert_eq!(
        buffer.snapshot().pulls.trimmed_frames,
        after.pulls.trimmed_frames
    );
    buffer.begin_session();
    assert_eq!(buffer.snapshot().pulls.trimmed_frames, 0);
}

#[test]
fn oversized_delivery_is_bounded_and_clear_forgets_the_stall() {
    let capacity = Sound::MAX_QUEUE as usize;
    let buffer = available_buffer();
    let allocated = buffer.queue.lock().unwrap().frames.capacity();
    let mut mixer = Mixer::default();
    let mut large = batch(2 * capacity);
    for (i, frame) in large.samples.iter_mut().enumerate() {
        *frame = [i as i16, !(i as i16)];
    }
    mixer.deliver(&buffer, &[large]);
    let skipped = mixer.output.len() - capacity;
    assert!(skipped > Sound::TARGET_QUEUE as usize);
    assert_eq!(mixer.health.dropped_frames, skipped as u64);
    assert_eq!(mixer.health.startup_silence_frames, 0);
    {
        let queue = buffer.queue.lock().unwrap();
        assert_eq!(queue.frames.capacity(), allocated);
        assert!(queue.frames == &mixer.output[skipped..]);
    }
    buffer.clear();
    mixer.deliver(&buffer, &[batch(800)]);
    let before = buffer.snapshot().queued_frames;
    assert!(before > u64::from(Sound::TARGET_QUEUE) + 1);
    assert_eq!(pull_frames(&buffer, 1), vec![[0, 0]]);
    assert_eq!(buffer.snapshot().queued_frames, before - 1);
    assert_eq!(buffer.snapshot().pulls.trimmed_frames, 0);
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

    /// Retries must not leave libasound's configuration behind.
    #[cfg(target_os = "linux")]
    pub(crate) fn check_alsa_release(&mut self, sdl: &Sdl) {
        assert!(self.subsystem.is_none());
        let alsa = sdl3::audio::drivers()
            .any(|driver| driver == "alsa")
            .then(Alsa::load)
            .flatten();
        let Some(alsa) = alsa else {
            println!("SDL or this system has no ALSA; skipped its release check");
            return;
        };
        // `alsa` keeps the library loaded, so its state stays readable.
        let symbol = |name: &std::ffi::CStr| {
            unsafe { sdl3::sys::loadso::SDL_LoadFunction(alsa.0.as_ptr(), name.as_ptr()) }
                .expect("libasound exports its configuration")
        };
        // ALSA declares `int snd_config_update(void)`. Opening a device
        // calls it, but that device may belong to the person testing.
        let update = unsafe {
            std::mem::transmute::<unsafe extern "C" fn(), unsafe extern "C" fn() -> std::ffi::c_int>(
                symbol(c"snd_config_update"),
            )
        };
        // `snd_config` is a pointer variable, not a function.
        let config = symbol(c"snd_config") as *const *const std::ffi::c_void;
        let configured = || !unsafe { *config }.is_null();
        let select = |driver| {
            assert!(sdl3::hint::set_with_priority(
                "SDL_AUDIO_DRIVER",
                driver,
                &sdl3::hint::Hint::Override
            ));
        };
        let selected = sdl3::hint::get("SDL_AUDIO_DRIVER").unwrap();
        select("alsa");
        for _ in 0..2 {
            self.subsystem = Some(sdl.audio().unwrap());
            assert_eq!(
                self.subsystem.as_ref().unwrap().current_audio_driver(),
                "alsa"
            );
            assert!(unsafe { update() } >= 0);
            assert!(configured());
            self.quit_subsystem();
            assert!(!configured());
        }
        select(&selected);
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
        // SDL rejects eight bytes of stereo PCM as a partial six-byte frame.
        assert!(unsafe {
            sdl3::sys::audio::SDL_SetAudioStreamFormat(stream.raw(), &source, std::ptr::null())
        });
        self.buffer
            .queue
            .lock()
            .unwrap()
            .frames
            .extend([[1, -1]; 2]);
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
        // The drain occurred outside an active producer interval. It was
        // still a failed submission, independent of any queue shortage.
        assert_eq!(queue.pulls.failed_writes, 1);
        assert_eq!(queue.pulls.failed_write_frames, 2);
        assert_eq!(queue.pulls.missing_frames, 0);
        drop(queue);
        self.retry_at = Instant::now();
    }

    pub(crate) fn check_recovered_write(&self) {
        // The reopened stereo stream should take a complete frame. The
        // callback holds the queue lock until the submission returns.
        self.buffer.queue.lock().unwrap().frames.push_back([3, -3]);
        let deadline = Instant::now() + Duration::from_secs(3);
        while !self.buffer.queue.lock().unwrap().frames.is_empty() {
            assert!(Instant::now() < deadline, "no pull after reopening");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(self.buffer.available());
        let mut mixer = Mixer::default();
        mixer.clear(&self.buffer);
        let pulls = self.buffer.snapshot().pulls;
        assert_eq!(pulls.failed_writes, 1);
        assert_eq!(pulls.failed_write_frames, 2);
        self.buffer.begin_session();
        let pulls = self.buffer.queue.lock().unwrap().pulls;
        assert_eq!(pulls.failed_writes, 0);
        assert_eq!(pulls.failed_write_frames, 0);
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
    mixer.deliver(&buffer, &[batch(4)]);
    buffer.queue.lock().unwrap().frames.truncate(12);
    assert_eq!(pull(6), 6);
    assert!(!buffer.low_reserve(), "exactly one more pull");
    assert_eq!(pull(4), 4);
    assert!(buffer.low_reserve(), "two frames remain after a full pull");
    assert_eq!(pull(0), 0);
    assert!(buffer.low_reserve());
    let low = buffer.snapshot();
    assert_eq!(low.queued_frames, 2);
    assert_eq!(low.pulls.requests, 2);
    assert_eq!(low.pulls.first_short_pull, None);
    // The next worker request starts with two frames left in the queue.
    buffer.finish_paced_request(33);
    buffer.begin_paced_request();
    assert_eq!(pull(5), 2);
    buffer.finish_paced_request(34);
    let drained = buffer.snapshot();
    assert_eq!(drained.queued_frames, 0);
    assert_eq!(drained.pulls.requests, 3);
    assert_eq!(drained.pulls.missing_frames, 3);
    let first = ShortPull {
        pull: 3,
        requested_frames: 5,
        supplied_frames: 2,
        worker_request: 34,
        during_request: true,
    };
    assert_eq!(drained.pulls.first_short_pull, Some(first));
    mixer.deliver(&buffer, &[batch(4)]);
    assert!(!buffer.low_reserve());
    let health = buffer.snapshot().pulls;
    assert_eq!(health.requests, 3);
    assert_eq!(health.low_after_pull, 2);
    assert_eq!(health.short_pulls, 1);
    assert_eq!(health.missing_frames, 3);

    for end in 0..3 {
        mixer.deliver(&buffer, &[batch(4)]);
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
    assert_eq!(buffer.snapshot().pulls.requests, 6);
    assert_eq!(buffer.snapshot().pulls.first_short_pull, Some(first));
    buffer.begin_session();
    assert_eq!(buffer.snapshot().pulls.requests, 0);
    assert_eq!(buffer.snapshot().pulls.first_short_pull, None);
    buffer.begin_paced_request();
    mixer.deliver(&buffer, &[batch(4)]);
    assert!(pull(13_000) < 13_000);
    let next = buffer.snapshot().pulls.first_short_pull.unwrap();
    assert_eq!((next.pull, next.worker_request), (1, 1));
    assert!(next.during_request);
}

#[test]
fn movie_sound_matches_normal_delivery_without_charging_pulls_to_the_game() {
    let buffer = available_buffer();
    let mut game = Mixer::default();
    let mut movie = Mixer::movie();
    let frames = Sound::MAX_QUEUE as usize + 1;
    game.deliver(&buffer, &[batch(800)]);
    let expected = pull_frames(&buffer, frames);
    assert!(expected.contains(&PCM));
    game.clear(&buffer);
    let before = buffer.snapshot().pulls;
    assert_eq!(before.requests, 1);
    movie.deliver(&buffer, &[batch(800)]);
    assert_eq!(pull_frames(&buffer, frames), expected);
    movie.clear(&buffer);
    let after = buffer.snapshot().pulls;
    assert_eq!(after.requests, before.requests);
    assert_eq!(after.missing_frames, before.missing_frames);
    game.deliver(&buffer, &[batch(800)]);
    pull_frames(&buffer, frames);
    assert_eq!(buffer.snapshot().pulls.requests, 2);
}

#[test]
fn a_reopen_between_fast_forward_batches_keeps_pulls_out_of_paced_health() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    let capacity = Sound::MAX_QUEUE as usize;
    let reserve = 2 * Sound::TARGET_QUEUE as usize;
    let pulls = || {
        let p = buffer.snapshot().pulls;
        [
            p.requests,
            p.low_after_pull,
            p.short_pulls,
            p.missing_frames,
            p.trimmed_frames,
        ]
    };
    // The first fast delivery uses tempo 1. Simulate a device reset
    // between its batches, after selecting the tempo. The second batch
    // resumes conversion on an empty queue with the same tempo.
    mixer.deliver_uncounted(&buffer, &[batch(64)], Instant::now());
    buffer.clear();
    mixer.convert(&buffer, &[batch(2 * capacity)], Some(1.0));

    // Lose a full reserve without demand, then trim and run short.
    // Playback still supplies the newest samples in both modes.
    let drain = || {
        assert_eq!(buffer.snapshot().queued_frames, capacity as u64);
        assert_eq!(pull_frames(&buffer, 16), vec![PCM; 16]);
        assert_eq!(pull_frames(&buffer, reserve + 1), vec![PCM; reserve]);
        assert_eq!(buffer.snapshot().queued_frames, 0);
    };
    drain();
    assert_eq!(pulls(), [0; 5]);

    // Leaving fast-forward discards the queue and restores 1x accounting.
    mixer.clear(&buffer);
    mixer.deliver(&buffer, &[batch(2 * capacity)]);
    drain();
    assert_eq!(pulls(), [2, 1, 1, 1, (capacity - reserve - 16) as u64]);
}

#[test]
fn fast_forward_sound_plays_without_counting_until_the_interval_ends() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    let mut now = Instant::now();
    let capacity = Sound::MAX_QUEUE as usize;
    // A quarter second of guest audio every millisecond is far beyond the
    // stretch, so the queue fills and keeps only the newest audio.
    for _ in 0..4 {
        now += Duration::from_millis(1);
        mixer.deliver_uncounted(&buffer, &[batch(capacity)], now);
    }
    let queued = buffer.snapshot().queued_frames as usize;
    assert_eq!(queued, capacity, "only the newest audio is kept");
    assert_eq!(pull_frames(&buffer, 16), vec![PCM; 16]);
    pull_frames(&buffer, capacity + 8);
    assert_eq!(mixer.health.batches, 0);
    assert_eq!(mixer.health.dropped_frames, 0);
    let pulls = buffer.snapshot().pulls;
    assert_eq!(pulls.first_short_pull, None);
    assert_eq!(
        (pulls.requests, pulls.short_pulls, pulls.trimmed_frames),
        (0, 0, 0)
    );
    // A step without audio keeps the queue and still counts nothing.
    mixer.deliver_uncounted(&buffer, &[batch(capacity)], now);
    mixer.deliver_uncounted(&buffer, &[batch(capacity)], now);
    mixer.deliver_uncounted(&buffer, &[], now);
    pull_frames(&buffer, 16);
    let pulls = buffer.snapshot().pulls;
    assert_eq!((pulls.requests, pulls.trimmed_frames), (0, 0));
    // Leaving fast-forward clears the queue, and 1x play counts again.
    mixer.clear(&buffer);
    assert_eq!(buffer.snapshot().queued_frames, 0);
    mixer.deliver(&buffer, &[batch(64)]);
    pull_frames(&buffer, 8);
    assert_eq!(mixer.health.batches, 1);
    assert_eq!(buffer.snapshot().pulls.requests, 1);
}

/// A 440 Hz tone at 48 kHz, from guest frame `first`.
fn tone(first: usize, frames: usize) -> AudioBatch {
    tone_of(440.0, first, frames)
}

fn tone_of(hertz: f64, first: usize, frames: usize) -> AudioBatch {
    AudioBatch {
        clock_hz: 48_000,
        clocks_per_sample: 1,
        samples: (first..first + frames)
            .map(|n| {
                let value =
                    (8_000.0 * (n as f64 * hertz / 48_000.0 * std::f64::consts::TAU).sin()) as i16;
                [value, value]
            })
            .collect(),
        incomplete: false,
    }
}

/// Fast-forward as the player runs it: clear the queue, then deliver
/// `frames` of guest audio per step at each interval in turn while the
/// device pulls in real time. Returns the steady pulls, after `warm_up`
/// steps, each checked whole with the queue below its limit.
fn fast_forward(
    mixer: &mut Mixer,
    buffer: &AudioBuffer,
    frames: usize,
    intervals_us: &[u64],
    steps: usize,
    warm_up: usize,
) -> Vec<[i16; 2]> {
    mixer.clear(buffer);
    let mut now = Instant::now();
    let mut played = Vec::new();
    for step in 0..steps {
        let interval = intervals_us[step % intervals_us.len()];
        now += Duration::from_micros(interval);
        mixer.deliver_uncounted(buffer, &[tone(step * frames, frames)], now);
        assert!(mixer.fast.is_some(), "step {step}");
        let dropped = buffer.queue.lock().unwrap().dropped_since_pull;
        let wanted = (48 * interval / 1_000) as usize;
        let pulled = pull_frames(buffer, wanted);
        if step >= warm_up {
            assert_eq!(dropped, 0, "step {step}: the queue never fills");
            assert_eq!(pulled.len(), wanted, "step {step}: the pull is whole");
            played.extend(pulled);
        }
    }
    played
}

fn frequency(played: &[[i16; 2]]) -> f64 {
    let rises = played
        .windows(2)
        .filter(|pair| pair[0][0] < 0 && pair[1][0] >= 0)
        .count();
    rises as f64 * 48_000.0 / played.len() as f64
}

#[test]
fn fast_forward_sound_follows_the_guest_speed_without_gaps_or_drops() {
    // The guest makes two fields of audio per 1x field.
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    let played = fast_forward(&mut mixer, &buffer, 1_600, &[16_667], 360, 60);
    let speed = mixer.fast.unwrap().speed().unwrap();
    assert!((speed - 2.0).abs() < 0.05, "measured speed {speed}");
    let frequency = frequency(&played);
    assert!((frequency - 440.0).abs() < 9.0, "{frequency} Hz");
    // 1x play ends the stretch.
    mixer.deliver(&buffer, &[batch(64)]);
    assert!(mixer.fast.is_none());
}

#[test]
fn fast_forward_speed_weighs_steps_by_their_time() {
    // Equal fields at uneven intervals: 50 ms of guest audio per step,
    // 83 ms per 5 steps, so 3.01x. A mean of per-step speeds says 4.8x.
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    let intervals = [4_000, 29_000, 11_000, 22_000, 17_000];
    fast_forward(&mut mixer, &buffer, 2_400, &intervals, 600, 100);
    let speed = mixer.fast.unwrap().speed().unwrap();
    assert!((speed - 3.01).abs() < 0.3, "measured speed {speed}");
}

#[test]
fn fast_forward_trim_drains_the_queue_just_past_the_stretch_limit() {
    // At 4.5x the speed is capped at 4, and only the fill trim keeps the
    // queue from filling.
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    fast_forward(&mut mixer, &buffer, 3_600, &[16_667], 360, 60);
}

#[test]
fn fast_forward_entry_starts_with_silence_then_shortened_sound() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    mixer.clear(&buffer);
    let start = Instant::now();
    mixer.deliver_uncounted(&buffer, &[tone(0, 1_600)], start);
    assert_eq!(mixer.fast.unwrap().speed(), None);
    let first = pull_frames(&buffer, Sound::MAX_QUEUE as usize);
    // The silence lasts as long as the stretcher's first sequence.
    let silence = mixer.stretch.latency();
    assert!(silence > Sound::TARGET_QUEUE as usize);
    assert!(first[..silence].iter().all(|&frame| frame == [0, 0]));
    // The stretcher holds the rest of its first sequence back.
    assert!(first.len() < silence + 1_600, "{} frames", first.len());
    mixer.deliver_uncounted(
        &buffer,
        &[tone(1_600, 1_600)],
        start + Duration::from_micros(16_667),
    );
    let speed = mixer.fast.unwrap().speed().unwrap();
    assert!((speed - 2.0).abs() < 0.01, "measured speed {speed}");
}

#[test]
fn fast_forward_sound_ends_without_audio_and_restarts_after_a_device_reset() {
    let warm = |mixer: &mut Mixer, buffer: &AudioBuffer| {
        fast_forward(mixer, buffer, 1_600, &[16_667], 30, 0);
        mixer.fast.unwrap().speed().unwrap()
    };
    for ending in 0..3 {
        let buffer = available_buffer();
        let mut mixer = Mixer::default();
        warm(&mut mixer, &buffer);
        match ending {
            0 => mixer.deliver_uncounted(&buffer, &[], Instant::now()),
            1 => mixer.clear(&buffer),
            _ => mixer.deliver(&buffer, &[batch(64)]),
        }
        assert!(mixer.fast.is_none(), "ending {ending}");
        assert_stretch_is_fresh(&mut mixer);
    }
    // A lost device restarts the stretch but keeps the speed.
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    let speed = warm(&mut mixer, &buffer);
    buffer.available.store(false, Ordering::Relaxed);
    let later = mixer.fast.unwrap().last + Duration::from_micros(16_667);
    mixer.deliver_uncounted(&buffer, &[tone(0, 1_600)], later);
    assert!(mixer.fast.is_some());
    assert_stretch_is_fresh(&mut mixer);
    // So does a device reset, and its startup silence comes first.
    buffer.available.store(true, Ordering::Relaxed);
    pull_frames(&buffer, Sound::MAX_QUEUE as usize);
    buffer.queue.lock().unwrap().reset = true;
    let later = later + Duration::from_micros(16_667);
    mixer.deliver_uncounted(&buffer, &[tone(0, 1_600)], later);
    let measured = mixer.fast.unwrap().speed().unwrap();
    assert!((measured - speed).abs() < 0.1, "{measured} after {speed}");
    let queued = pull_frames(&buffer, Sound::MAX_QUEUE as usize);
    assert!(
        queued[..Sound::TARGET_QUEUE as usize]
            .iter()
            .all(|&frame| frame == [0, 0])
    );
}

/// The stretcher holds nothing: the same audio gives what a new one does.
fn assert_stretch_is_fresh(mixer: &mut Mixer) {
    let input = tone(0, 9_600).samples;
    let (mut fresh, mut used) = (Vec::new(), Vec::new());
    TimeStretch::new(OUTPUT_RATE).process(&input, 2.0, &mut fresh);
    mixer.stretch.process(&input, 2.0, &mut used);
    assert_eq!(fresh, used);
    mixer.stretch.reset();
}

#[test]
fn fast_forward_entry_at_1x_plays_without_a_shortage() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    fast_forward(&mut mixer, &buffer, 800, &[16_667], 120, 0);
}

#[test]
fn fast_forward_speed_counts_deliveries_at_the_same_instant() {
    // Two fields delivered together every 16.667 ms: 2x.
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    mixer.clear(&buffer);
    let start = Instant::now();
    for step in 0..120 {
        let now = start + Duration::from_micros(16_667) * step;
        let first = step as usize * 1_600;
        mixer.deliver_uncounted(&buffer, &[tone(first, 800)], now);
        mixer.deliver_uncounted(&buffer, &[tone(first + 800, 800)], now);
        if step == 0 {
            // The second batch adds guest audio before any real time passes.
            assert_eq!(mixer.fast.unwrap().speed(), None);
        }
        pull_frames(&buffer, 800);
    }
    let speed = mixer.fast.unwrap().speed().unwrap();
    assert!((speed - 2.0).abs() < 0.05, "measured speed {speed}");
}

#[test]
fn fast_forward_speed_recovers_soon_after_a_host_stall() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    fast_forward(&mut mixer, &buffer, 1_600, &[16_667], 60, 0);
    let mut now = mixer.fast.unwrap().last + Duration::from_secs(10);
    mixer.deliver_uncounted(&buffer, &[tone(0, 1_600)], now);
    for step in 0..30 {
        now += Duration::from_micros(16_667);
        mixer.deliver_uncounted(&buffer, &[tone(step * 1_600, 1_600)], now);
    }
    // Half a second later the estimate is most of the way back.
    let speed = mixer.fast.unwrap().speed().unwrap();
    assert!(speed > 1.6, "measured speed {speed}");
}

#[test]
fn a_device_reset_restarts_the_fast_forward_stretch() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    fast_forward(&mut mixer, &buffer, 1_600, &[16_667], 30, 0);
    let speed = mixer.fast.unwrap().speed().unwrap();
    // A reopened device starts empty.
    buffer.clear();
    buffer.queue.lock().unwrap().reset = true;
    let later = mixer.fast.unwrap().last + Duration::from_micros(16_667);
    // Just under one sequence: a fresh stretcher emits none of it.
    let held = mixer.stretch.latency() - 40;
    mixer.deliver_uncounted(&buffer, &[tone(0, held)], later);
    let queued = pull_frames(&buffer, Sound::MAX_QUEUE as usize);
    assert_eq!(queued, vec![[0, 0]; mixer.stretch.latency()]);
    let measured = mixer.fast.unwrap().speed().unwrap();
    assert!((measured - speed).abs() < 0.2, "{measured} after {speed}");
}

#[test]
fn volume_changes_without_a_jump_and_full_volume_leaves_samples_alone() {
    let samples: Vec<_> = (0..480).map(|n| [n * 60, -n * 60 - 1]).collect();
    let mut full = samples.clone();
    scale(&mut full, 1.0, 1.0);
    assert_eq!(full, samples);

    // Even steps down to the new volume, which the next pull holds.
    let mut output = vec![[i16::MAX, i16::MIN]; 480];
    scale(&mut output, 1.0, 0.25);
    let largest = |output: &[[i16; 2]]| {
        let steps = output.windows(2).map(|pair| pair[0][0] - pair[1][0]);
        steps.max().unwrap()
    };
    assert_eq!(output[479], [8192, -8192]);
    assert!(output[0][0] > 32_000 && largest(&output) <= 52);
    scale(&mut output[..1], 0.25, 0.25);
    assert_eq!(output[0], [8179, -8179]);

    // Silence, and back from it at full scale without wrapping.
    let mut output = vec![[i16::MAX, i16::MIN]; 480];
    scale(&mut output, 0.0, 0.0);
    assert_eq!(output, [[0; 2]; 480]);
    let mut output = vec![[i16::MAX, i16::MIN]; 480];
    scale(&mut output, 0.0, 1.0);
    assert!(output.is_sorted());
    assert!(output.iter().all(|frame| frame[0] >= 0 && frame[1] <= 0));
    scale(&mut [], 1.0, 0.0);
}

#[test]
fn the_device_gets_the_current_volume() {
    let buffer = Arc::new(AudioBuffer::default());
    let mut playback = Playback {
        buffer: Arc::clone(&buffer),
        output: Vec::new(),
        gain: buffer.gain(),
    };
    let mut fill = |gain| {
        buffer.set_gain(gain);
        let queue = &mut *buffer.queue.lock().unwrap();
        queue.frames.extend([[1000, -1000]; 100]);
        playback.fill(queue, 100);
        (playback.output[0][0], playback.output[99])
    };
    assert_eq!(fill(1.0), (1000, [1000, -1000]));
    // Down over this output, and settled in the next.
    assert_eq!(fill(0.5), (995, [500, -500]));
    assert_eq!(fill(0.5), (500, [500, -500]));
    assert_eq!(fill(0.0), (495, [0, 0]));
}

/// Play a tone to a device that pulls `request` frames at a time, with each
/// field at its host time in microseconds and whether it repays lag. Returns
/// what the device gets, with silence for what is missing.
fn paced(
    mixer: &mut Mixer,
    buffer: &AudioBuffer,
    request: usize,
    fields: &[(u64, bool)],
    hertz: f64,
) -> Vec<[i16; 2]> {
    let mut played = Vec::new();
    for (index, &(at, repaying)) in fields.iter().enumerate() {
        while played.len() as u64 * 1_000 / 48 <= at {
            let mut pull = pull_frames(buffer, request);
            pull.resize(request, [0, 0]);
            played.extend(pull);
        }
        if repaying {
            mixer.cap_backlog(buffer);
        }
        mixer.deliver(buffer, &[tone_of(hertz, index * 800, 800)]);
    }
    played
}

/// When the player runs each field, given the periods that it works on it, and
/// whether it then repays lag. It gives up lag of over 16 periods.
fn fields(work: impl IntoIterator<Item = f64>) -> Vec<(u64, bool)> {
    let period = 1e6 / 60.0;
    let (mut due, mut now) = (0.0, 0.0);
    work.into_iter()
        .map(|work| {
            let late = now > due;
            let start = f64::max(now, due);
            now = start + work * period;
            due += period;
            if now - due > 16.0 * period {
                due = now;
            }
            (start as u64, late)
        })
        .collect()
}

#[test]
fn sound_goes_on_at_its_pitch_through_a_slow_second() {
    for (request, hertz) in [256, 480, 1_024, 1_600]
        .into_iter()
        .flat_map(|request| [(request, 440.0), (request, 70.0)])
    {
        for speed in [0.95, 0.9, 0.8] {
            let name = format!("{hertz} Hz, pulls of {request} at {speed}");
            let slow = 180..180 + (60.0 * speed) as u32;
            // The lag is repaid at twice full speed.
            let work = |index| {
                if slow.contains(&index) {
                    1.0 / speed
                } else {
                    0.5
                }
            };
            let buffer = available_buffer();
            let mut mixer = Mixer::default();
            let times = fields((0..600).map(work));
            let played = paced(&mut mixer, &buffer, request, &times, hertz);
            let pulls = buffer.snapshot().pulls;
            assert_eq!(pulls.short_pulls, 0, "{name}");
            assert_eq!(mixer.health.recovery_silence_frames, 0, "{name}");
            // What was missing played twice, and then about as much was left out.
            let lag = (1.0 - speed) * 48_000.0;
            let repeated = mixer.health.repeated_frames as f64;
            assert!((repeated - lag).abs() < 2_600.0, "{name}: {repeated}");
            assert!(pulls.trimmed_frames as f64 <= repeated, "{name}");
            assert!(buffer.snapshot().queued_frames < 6_000, "{name}");
            // No join is steeper than the tone, after the startup silence.
            let sound = &played[4_800..];
            let steepest = sound
                .windows(2)
                .map(|pair| (i32::from(pair[1][0]) - i32::from(pair[0][0])).abs())
                .max()
                .unwrap();
            let allowed = 8_000.0 * (hertz / 48_000.0 * std::f64::consts::TAU) * 1.02 + 2.0;
            assert!(f64::from(steepest) <= allowed, "{name}: {steepest}");
            let frequency = frequency(sound);
            assert!((frequency - hertz).abs() < 1.0, "{name}: {frequency} Hz");
        }
    }
}

/// Short hitches keep coming, and the host repays each at four times full
/// speed. Leaving out more than the excess would starve the next one.
#[test]
fn repeated_hitches_lose_no_more_sound_than_they_must() {
    for request in [256, 480, 1_024] {
        let buffer = available_buffer();
        let mut mixer = Mixer::default();
        let work = |index| if index % 45 == 44 { 2.9 } else { 0.25 };
        let times = fields((0..3_600).map(work));
        paced(&mut mixer, &buffer, request, &times, 440.0);
        let pulls = buffer.snapshot().pulls;
        let lost = pulls.missing_frames + mixer.health.recovery_silence_frames;
        assert_eq!(lost, 0, "pulls of {request}");
        assert!(mixer.health.repeated_frames > 0);
    }
}

/// A host that keeps up, but delivers its fields up to `late` us late in turns.
#[test]
fn uneven_delivery_repeats_nothing() {
    for (request, late) in [256, 480, 1_024, 1_600, 2_048, 3_072, 4_096]
        .into_iter()
        .flat_map(|request| [0, 3_000, 8_000].map(|late| (request, late)))
    {
        let fields: Vec<_> = (0..1_200)
            .map(|index| (index * 50_000 / 3 + index % 3 * late / 2, false))
            .collect();
        let buffer = available_buffer();
        let mut mixer = Mixer::default();
        paced(&mut mixer, &buffer, request, &fields, 440.0);
        let name = format!("pulls of {request}, {late} us late");
        assert_eq!(mixer.health.repeated_frames, 0, "{name}");
        assert_eq!(buffer.snapshot().pulls.short_pulls, 0, "{name}");
    }
}

#[test]
fn a_guest_gap_lets_the_queue_drain_without_repeating_the_old_sound() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    mixer.deliver(&buffer, &[batch(3_200)]);
    // Leave a full reserve of the old sound, so restarting adds no silence.
    let target = Sound::TARGET_QUEUE as usize;
    let queued = buffer.snapshot().queued_frames as usize;
    pull_frames(&buffer, queued - target);
    mixer.deliver(&buffer, &[]);

    let mut quiet = batch(160);
    quiet.samples.fill([0, 0]);
    mixer.deliver(&buffer, &[quiet]);
    assert_eq!(pull_frames(&buffer, target), vec![PCM; target]);

    // This late batch is too short to extend by itself. The player
    // must use the new interval's first batch and repeat only silence.
    let mut late = batch(480);
    late.samples.fill([0, 0]);
    mixer.deliver(&buffer, &[late]);
    let sound = pull_frames(&buffer, buffer.snapshot().queued_frames as usize);
    assert!(mixer.health.repeated_frames > 0);
    assert!(sound.len() >= 160 + 480);
    assert!(sound.iter().all(|frame| *frame == [0, 0]));
}

/// Sound from before a pause is not repeated after it.
#[test]
fn a_new_interval_repeats_only_its_own_sound() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    let mut loud = batch(4_000);
    loud.samples.fill([20_000, -20_000]);
    mixer.deliver(&buffer, &[loud]);
    mixer.clear(&buffer);
    // The first batch is short, so that the next looks back past it.
    mixer.deliver(&buffer, &[batch(64)]);
    pull_frames(&buffer, buffer.snapshot().queued_frames as usize - 400);
    mixer.deliver(&buffer, &[batch(800)]);
    let sound = pull_frames(&buffer, buffer.snapshot().queued_frames as usize);
    assert!(sound.iter().all(|frame| frame[0] <= PCM[0]));
    assert!(mixer.health.repeated_frames > 0);
}

/// The silence that follows a shortage is reserve enough.
#[test]
fn a_refill_repeats_nothing_as_well() {
    let buffer = available_buffer();
    let mut mixer = Mixer::default();
    mixer.deliver(&buffer, &[batch(800)]);
    let queued = buffer.snapshot().queued_frames as usize;
    pull_frames(&buffer, queued + 1);
    mixer.deliver(&buffer, &[batch(800)]);
    assert_ne!(mixer.health.recovery_silence_frames, 0);
    assert_eq!(mixer.health.repeated_frames, 0);
}
