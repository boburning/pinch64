// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::AudioBatch;
use pinch64_host::{OUTPUT_RATE, QueueSteering, Resampler};
use pinch64_sdl::{QueuePlan, Sound};
use sdl3::AudioSubsystem;
use sdl3::audio::{AudioCallback, AudioFormat, AudioSpec, AudioStream, AudioStreamWithCallback};
use sdl3::event::Event;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(test)]
mod tests;

struct Queue {
    frames: VecDeque<[i16; 2]>,
    reset: bool,
}

/// Stereo PCM for SDL's device thread. Neither the producer nor callback
/// depends on Qt presenting a frame or processing a timer.
pub(crate) struct AudioBuffer {
    queue: Mutex<Queue>,
    available: AtomicBool,
}

impl Default for AudioBuffer {
    fn default() -> Self {
        Self {
            queue: Mutex::new(Queue {
                frames: VecDeque::with_capacity(Sound::MAX_QUEUE as usize),
                reset: false,
            }),
            available: AtomicBool::new(false),
        }
    }
}

impl AudioBuffer {
    pub(crate) fn available(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }

    fn clear(&self) {
        let mut queue = self.queue.lock().unwrap();
        queue.frames.clear();
        queue.reset = true;
    }
}

/// Session totals measured by the producer, before SDL device conversion.
/// A low queue at delivery does not prove an audible endpoint glitch.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub(crate) struct AudioHealth {
    batches: u64,
    dry_restarts: u64,
    dropped_frames: u64,
    peak_frames: u64,
    unavailable_batches: u64,
}

/// Worker-owned rate conversion and buffering. Reuse the diagnostic's
/// queue targets, steering and restart behavior with a callback-owned device.
pub(crate) struct Mixer {
    resampler: Resampler,
    output: Vec<[i16; 2]>,
    started: bool,
    pub(crate) health: AudioHealth,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            resampler: Resampler::new(OUTPUT_RATE),
            output: Vec::with_capacity(Sound::MAX_QUEUE as usize),
            started: false,
            health: AudioHealth::default(),
        }
    }
}

impl Mixer {
    fn guest_silent(&mut self) {
        self.resampler.reset();
        self.started = false;
    }

    pub(crate) fn clear(&mut self, buffer: &AudioBuffer) {
        buffer.clear();
        self.guest_silent();
    }

    pub(crate) fn deliver(&mut self, buffer: &AudioBuffer, batches: &[AudioBatch]) {
        if batches.is_empty() {
            self.guest_silent();
            return;
        }
        let steering = QueueSteering {
            target_frames: Sound::TARGET_QUEUE,
            max_deviation: QueueSteering::DEFAULT_MAX_DEVIATION,
        };
        for batch in batches {
            let queued = {
                let mut queue = buffer.queue.lock().unwrap();
                if !buffer.available() {
                    self.health.unavailable_batches += 1;
                    self.guest_silent();
                    continue;
                }
                // Removal and reopen can both happen between guest fields.
                if std::mem::take(&mut queue.reset) {
                    self.guest_silent();
                }
                queue.frames.len() as u32
            };
            let plan = QueuePlan::new(Some(queued), self.started, steering);
            self.output.clear();
            self.output.resize(plan.silence as usize, [0, 0]);
            self.resampler.process(batch, plan.ratio, &mut self.output);
            let mut queue = buffer.queue.lock().unwrap();
            if queue.reset || !buffer.available() {
                // Never enqueue a conversion from before a device reset.
                self.health.unavailable_batches += 1;
                self.guest_silent();
                continue;
            }
            let frames = &mut queue.frames;
            // The device may have taken more frames during conversion.
            let room = Sound::MAX_QUEUE as usize - frames.len();
            frames.extend(self.output.iter().take(room).copied());
            self.health.batches += 1;
            self.health.dry_restarts += u64::from(plan.underrun);
            self.health.dropped_frames += self.output.len().saturating_sub(room) as u64;
            self.health.peak_frames = self.health.peak_frames.max(frames.len() as u64);
            self.started = true;
        }
    }
}

struct Playback {
    buffer: Arc<AudioBuffer>,
    output: Vec<[i16; 2]>,
}

impl AudioCallback<i16> for Playback {
    fn callback(&mut self, stream: &mut AudioStream, requested_samples: i32) {
        let mut queue = self.buffer.queue.lock().unwrap();
        let frames = &mut queue.frames;
        let requested_frames = (requested_samples.max(0) as usize) / 2;
        let count = requested_frames.min(frames.len());
        self.output.clear();
        self.output.extend(frames.drain(..count));
        // SDL fills the remainder with silence if the producer is late.
        if !self.output.is_empty() && stream.put_data_i16(self.output.as_flattened()).is_err() {
            self.buffer.available.store(false, Ordering::Relaxed);
        }
    }
}

// sdl3 0.23.0 drops callback userdata before its stream. Detach the
// callback under SDL's stream lock before the Rust binding drops either one.
struct PlaybackStream(AudioStreamWithCallback<Playback>);

impl Drop for PlaybackStream {
    fn drop(&mut self) {
        // The owner still holds a valid stream. SDL synchronizes this setter
        // with an in-flight callback and a null callback removes future calls.
        unsafe {
            sdl3::sys::audio::SDL_SetAudioStreamGetCallback(
                self.0.raw(),
                None,
                std::ptr::null_mut(),
            );
        }
    }
}

/// SDL subsystem and stream lifetime stay on the application thread. SDL
/// owns its callback thread and migrates a default playback stream when able.
pub(crate) struct DeviceOutput {
    stream: Option<PlaybackStream>,
    subsystem: AudioSubsystem,
    buffer: Arc<AudioBuffer>,
}

impl Drop for DeviceOutput {
    fn drop(&mut self) {
        self.buffer.available.store(false, Ordering::Relaxed);
        self.stream = None;
        self.buffer.clear();
    }
}

impl DeviceOutput {
    pub(crate) fn new(subsystem: AudioSubsystem, buffer: Arc<AudioBuffer>) -> Self {
        let mut output = Self {
            stream: None,
            subsystem,
            buffer,
        };
        output.open();
        output
    }

    pub(crate) fn event(&mut self, event: &Event) {
        match *event {
            Event::AudioDeviceAdded {
                iscapture: false, ..
            } if self.stream.is_none() => self.open(),
            Event::AudioDeviceRemoved {
                iscapture: false,
                which,
                ..
            } if self
                .stream
                .as_ref()
                .and_then(|stream| stream.0.device_id())
                .is_some_and(|device| device.id().0 == which) =>
            {
                self.buffer.available.store(false, Ordering::Relaxed);
                self.stream = None;
                self.buffer.clear();
                self.open();
            }
            _ => {}
        }
    }

    fn open(&mut self) {
        let spec = AudioSpec {
            freq: Some(OUTPUT_RATE as i32),
            channels: Some(2),
            format: Some(AudioFormat::s16_sys()),
        };
        let playback = Playback {
            buffer: Arc::clone(&self.buffer),
            output: Vec::with_capacity(Sound::MAX_QUEUE as usize),
        };
        self.stream = self
            .subsystem
            .default_playback_device()
            .open_playback_stream_with_callback(&spec, playback)
            .map(PlaybackStream)
            .and_then(|stream| {
                stream.0.resume()?;
                Ok(stream)
            })
            .inspect_err(|error| eprintln!("open playback: {error}"))
            .ok();
        self.buffer
            .available
            .store(self.stream.is_some(), Ordering::Relaxed);
    }
}
