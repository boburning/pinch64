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
