// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::AudioBatch;
use pinch64_host::{OUTPUT_RATE, QueueSteering, Resampler, Splicer, TimeStretch};
use pinch64_sdl::{QueuePlan, Sound};
use sdl3::audio::{AudioCallback, AudioFormat, AudioSpec, AudioStream, AudioStreamWithCallback};
use sdl3::event::Event;
use sdl3::sys::audio::{SDL_AudioDeviceID, SDL_GetAudioDeviceName, SDL_IsAudioDevicePhysical};
use sdl3::{AudioSubsystem, Sdl};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Game,
    FastForward,
    Movie,
}

struct Queue {
    frames: VecDeque<[i16; 2]>,
    reset: bool,
    active: bool,
    short_since_delivery: bool,
    last_request: usize,
    dropped_since_pull: usize,
    /// Requests, shortages and trims describe only 1x game play.
    source: Source,
    pulls: PullHealth,
}

/// Stereo PCM for SDL's device thread. Neither the producer nor callback
/// depends on the UI presenting a frame or processing a timer.
pub(crate) struct AudioBuffer {
    queue: Mutex<Queue>,
    available: AtomicBool,
    low: AtomicBool,
    /// One worker writes twice the completed 1x request count, with the
    /// low bit set while the next request is in progress. The callback
    /// needs only this sample, never the worker's output lock or a clock.
    paced_position: AtomicU64,
    /// The bits of the player's volume as a factor. Only the callback uses
    /// it, on what it hands to the device.
    gain: AtomicU32,
}

impl Default for AudioBuffer {
    fn default() -> Self {
        Self {
            queue: Mutex::new(Queue {
                frames: VecDeque::with_capacity(Sound::MAX_QUEUE as usize),
                reset: false,
                active: false,
                short_since_delivery: false,
                last_request: 0,
                dropped_since_pull: 0,
                source: Source::Game,
                pulls: PullHealth::default(),
            }),
            available: AtomicBool::new(false),
            low: AtomicBool::new(false),
            paced_position: AtomicU64::new(0),
            gain: AtomicU32::new(1.0_f32.to_bits()),
        }
    }
}

impl AudioBuffer {
    pub(crate) fn available(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }

    pub(crate) fn set_gain(&self, gain: f32) {
        self.gain.store(gain.to_bits(), Ordering::Relaxed);
    }

    pub(crate) fn gain(&self) -> f32 {
        f32::from_bits(self.gain.load(Ordering::Relaxed))
    }

    /// Advisory only. No queue lock or SDL call on the worker's decision path.
    pub(crate) fn low_reserve(&self) -> bool {
        self.available() && self.low.load(Ordering::Relaxed)
    }

    /// Sample only when a diagnostic is requested. The worker may have
    /// stopped publishing fields while the device continues to pull.
    pub(crate) fn snapshot(&self) -> QueueHealth {
        let queue = self.queue.lock().unwrap();
        QueueHealth {
            queued_frames: queue.frames.len() as u64,
            pulls: queue.pulls,
        }
    }

    fn finish_interval(&self, discard: bool) {
        let mut queue = self.queue.lock().unwrap();
        if discard {
            queue.frames.clear();
            queue.dropped_since_pull = 0;
            queue.reset = true;
            // Only a discard ends fast-forward sound: its audio may stay
            // queued across a step without audio.
            queue.source = Source::Game;
        }
        queue.active = false;
        queue.short_since_delivery = false;
        queue.last_request = 0;
        self.low.store(false, Ordering::Relaxed);
    }

    fn clear(&self) {
        self.finish_interval(true);
    }

    pub(crate) fn begin_session(&self) {
        let mut queue = self.queue.lock().unwrap();
        self.paced_position.store(0, Ordering::Relaxed);
        queue.pulls = PullHealth::default();
    }

    pub(crate) fn begin_paced_request(&self) {
        self.paced_position.fetch_or(1, Ordering::Relaxed);
    }

    pub(crate) fn finish_paced_request(&self, requests: u64) {
        self.paced_position.store(requests << 1, Ordering::Relaxed);
    }

    fn pull(&self, queue: &mut Queue, requested: usize, output: &mut Vec<[i16; 2]>) {
        // A device can open long before its first pull, or go silent while
        // still open. After losing a full reserve without any demand, skip
        // stale audio once. Wait for the actual request so a large callback
        // still gets every frame the full queue could have supplied.
        let target = Sound::TARGET_QUEUE as usize;
        if requested != 0 && std::mem::take(&mut queue.dropped_since_pull) >= target {
            // Leave an extra target for bursts as pulls resume. The
            // ordinary steering target stays at 50 ms.
            let keep = requested.saturating_add(2 * target);
            let trim = queue.frames.len().saturating_sub(keep);
            queue.frames.drain(..trim);
            if queue.source == Source::Game {
                queue.pulls.trimmed_frames += trim as u64;
            }
        }
        let supplied = requested.min(queue.frames.len());
        output.clear();
        output.extend(queue.frames.drain(..supplied));
        if !queue.active || requested == 0 {
            return;
        }
        queue.last_request = requested;
        queue.short_since_delivery |= supplied < requested;
        if queue.source != Source::Game {
            return;
        }
        let low = queue.frames.len() < requested;
        queue.pulls.requests += 1;
        queue.pulls.low_after_pull += u64::from(low);
        if supplied < requested {
            queue.pulls.short_pulls += 1;
            queue.pulls.missing_frames += (requested - supplied) as u64;
            queue.pulls.first_short_pull.get_or_insert_with(|| {
                let position = self.paced_position.load(Ordering::Relaxed);
                ShortPull {
                    pull: queue.pulls.requests,
                    requested_frames: requested as u64,
                    supplied_frames: supplied as u64,
                    worker_request: position.div_ceil(2),
                    during_request: position & 1 != 0,
                }
            });
        }
        self.low.store(low, Ordering::Relaxed);
    }
}

/// A measured deficit and a single observation of the paced worker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShortPull {
    /// One-based measured pull in this session.
    pub pull: u64,
    pub requested_frames: u64,
    pub supplied_frames: u64,
    /// Session request in progress or, between requests, the last completed one.
    pub worker_request: u64,
    pub during_request: bool,
}

/// Active-interval demand and session-wide backlog trims and submission failures.
#[derive(Clone, Copy, Default)]
pub struct PullHealth {
    pub requests: u64,
    pub low_after_pull: u64,
    pub short_pulls: u64,
    pub missing_frames: u64,
    pub first_short_pull: Option<ShortPull>,
    pub failed_writes: u64,
    pub failed_write_frames: u64,
    pub trimmed_frames: u64,
}

/// One observation under the queue lock, before SDL device conversion.
pub struct QueueHealth {
    pub queued_frames: u64,
    pub pulls: PullHealth,
}

/// Session totals measured by the producer, before SDL device conversion.
/// A low queue at delivery does not prove an audible endpoint glitch.
#[derive(Clone, Copy, Default)]
pub struct AudioHealth {
    pub batches: u64,
    pub dry_restarts: u64,
    pub startup_silence_frames: u64,
    pub recovery_silence_frames: u64,
    pub dropped_frames: u64,
    pub peak_frames: u64,
    /// Extra frames queued to repeat sound when the queue ran low.
    pub repeated_frames: u64,
    pub unavailable_batches: u64,
    pub low_at_step_start: u64,
}

/// Worker-owned rate conversion and buffering. Reuse the diagnostic's
/// queue targets and steering. Callback demand determines when to restart.
pub(crate) struct Mixer {
    movie: bool,
    resampler: Resampler,
    output: Vec<[i16; 2]>,
    started: bool,
    /// Joins 1x sound where the guest falls behind and catches up.
    splicer: Splicer,
    /// Fast-forward sound, shortened to the measured guest speed.
    stretch: TimeStretch,
    stretched: Vec<[i16; 2]>,
    fast: Option<FastClock>,
    pub(crate) health: AudioHealth,
    #[cfg(test)]
    before_enqueue: Option<fn(&AudioBuffer)>,
}

/// The guest audio rate during fast-forward, in multiples of real time.
#[derive(Clone, Copy)]
struct FastClock {
    last: Instant,
    /// Guest seconds of audio and real seconds since fast-forward began,
    /// each decayed by [`SPEED_SMOOTHING`]. Their ratio is the speed.
    guest: f64,
    real: f64,
}

impl FastClock {
    /// The measured speed, or `None` before any real time has passed.
    fn speed(&self) -> Option<f64> {
        if self.real > 0.0 {
            Some(self.guest / self.real)
        } else {
            None
        }
    }
}

/// The fastest guest speed fast-forward sound follows. Past it, joins come
/// too close together to sound like the game. The fill trim may still
/// raise the tempo to 5 to drain the queue; faster guests fill it, and it
/// keeps only the newest audio as before.
const MAX_STRETCH: f64 = 4.0;
/// How far the queue's fill may raise or lower the tempo.
const FILL_TRIM: std::ops::RangeInclusive<f64> = 0.8..=1.25;
/// Time constant, in seconds, of the guest speed estimate.
const SPEED_SMOOTHING: f64 = 0.25;
/// The most real time, in seconds, one fast-forward delivery counts.
const MAX_GAP: f64 = SPEED_SMOOTHING;

impl Default for Mixer {
    fn default() -> Self {
        Self {
            movie: false,
            resampler: Resampler::new(OUTPUT_RATE),
            output: Vec::with_capacity(Sound::MAX_QUEUE as usize),
            started: false,
            splicer: Splicer::new(OUTPUT_RATE),
            stretch: TimeStretch::new(OUTPUT_RATE),
            stretched: Vec::new(),
            fast: None,
            health: AudioHealth::default(),
            #[cfg(test)]
            before_enqueue: None,
        }
    }
}

impl Mixer {
    /// Use ordinary conversion with separate diagnostics. Discard the
    /// movie queue before handing the device back to the game.
    pub(crate) fn movie() -> Self {
        Self {
            movie: true,
            ..Self::default()
        }
    }

    /// Restart conversion after a gap. A fast-forward stretch restarts
    /// too but keeps its speed, and its startup silence lasts as long as
    /// the stretcher's first sequence.
    fn guest_silent(&mut self) {
        self.resampler.reset();
        self.started = false;
        self.splicer.reset();
        self.stretch.reset();
    }

    /// The tempo for fast-forward audio delivered at `now`: the guest's
    /// audio rate over real time, at most [`MAX_STRETCH`], then trimmed by
    /// the queue's fill so it returns to its target. Real time is measured
    /// from the previous delivery, so the first delivery plays at 1. A gap
    /// counts as at most [`MAX_GAP`], so a host stall can't hold the speed
    /// down for long.
    fn fast_tempo(&mut self, batches: &[AudioBatch], queued: usize, now: Instant) -> f64 {
        let guest: f64 = batches
            .iter()
            .filter(|batch| batch.clock_hz != 0 && batch.clocks_per_sample != 0)
            .map(|batch| {
                batch.samples.len() as f64 * f64::from(batch.clocks_per_sample)
                    / f64::from(batch.clock_hz)
            })
            .sum();
        let Some(clock) = &mut self.fast else {
            // Real time starts now; this audio came before it.
            self.fast = Some(FastClock {
                last: now,
                guest: 0.0,
                real: 0.0,
            });
            return 1.0;
        };
        let elapsed = now
            .saturating_duration_since(clock.last)
            .as_secs_f64()
            .min(MAX_GAP);
        let decay = (-elapsed / SPEED_SMOOTHING).exp();
        clock.guest = clock.guest * decay + guest;
        clock.real = clock.real * decay + elapsed;
        clock.last = now;
        let Some(speed) = clock.speed() else {
            return 1.0;
        };
        let fill = queued as f64 / f64::from(Sound::TARGET_QUEUE);
        let tempo =
            speed.clamp(1.0, MAX_STRETCH) * fill.clamp(*FILL_TRIM.start(), *FILL_TRIM.end());
        tempo.max(1.0)
    }

    pub(crate) fn clear(&mut self, buffer: &AudioBuffer) {
        buffer.finish_interval(true);
        self.guest_silent();
        self.fast = None;
    }

    /// Deliver fast-forward sound at `now`, shortened to the guest's speed
    /// at the same pitch, up to [`MAX_STRETCH`] (5 with the fill trim).
    /// Faster, only the newest audio fits the queue, so it plays in
    /// pieces. Neither the producer's health nor the device's requests,
    /// shortages and trims count it until `clear` discards the queue.
    pub(crate) fn deliver_uncounted(
        &mut self,
        buffer: &AudioBuffer,
        batches: &[AudioBatch],
        now: Instant,
    ) {
        let queued = buffer.queue.lock().unwrap().frames.len();
        let tempo = self.fast_tempo(batches, queued, now);
        let health = self.health;
        self.convert(buffer, batches, Some(tempo));
        self.health = health;
    }

    pub(crate) fn deliver(&mut self, buffer: &AudioBuffer, batches: &[AudioBatch]) {
        if self.fast.take().is_some() {
            self.stretch.reset();
        }
        self.convert(buffer, batches, None);
    }

    /// While the worker repays pacing lag, guest PCM arrives faster than
    /// the device plays it. Leave out the oldest frames above the steering
    /// target and the latest pull, so a repaid burst leaves no lasting latency.
    /// Up to 20 ms of them can stay, for the steering to drain.
    pub(crate) fn cap_backlog(&self, buffer: &AudioBuffer) {
        let mut queue = buffer.queue.lock().unwrap();
        let keep = Sound::TARGET_QUEUE as usize + queue.last_request;
        let trim = queue.frames.len().saturating_sub(keep);
        if trim != 0 {
            let left_out = self.splicer.leave_out(&mut queue.frames, trim);
            queue.pulls.trimmed_frames += left_out as u64;
        }
    }

    /// Whether the queue, with `queued` frames and the converted batch, is so
    /// short that the guest must be behind, for a device that last pulled
    /// `request` frames.
    ///
    /// Pulls and deliveries don't take even turns, so a queue that is at its
    /// target on average varies by half a pull either way. The limit is halfway
    /// from there to where the next pull comes up short. For pulls so large
    /// that this is no margin, it is only somewhat below that range.
    fn behind(&self, queued: usize, request: usize) -> bool {
        let steady = Sound::TARGET_QUEUE as usize + self.output.len();
        let least = steady.saturating_sub(request / 2);
        request != 0 && queued + self.output.len() < ((least + request) / 2).min(least * 7 / 8)
    }

    fn convert(&mut self, buffer: &AudioBuffer, batches: &[AudioBatch], tempo: Option<f64>) {
        if batches.is_empty() {
            if self.started {
                buffer.finish_interval(false);
            }
            self.guest_silent();
            // Without guest audio there's no speed to follow.
            self.fast = None;
            return;
        }
        let steering = QueueSteering {
            target_frames: Sound::TARGET_QUEUE,
            max_deviation: QueueSteering::DEFAULT_MAX_DEVIATION,
        };
        for batch in batches {
            let (queued, request, short) = {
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
                (
                    queue.frames.len() as u32,
                    queue.last_request,
                    queue.short_since_delivery,
                )
            };
            let plan = QueuePlan::new(Some(queued), self.started, steering);
            self.output.clear();
            if !self.started {
                // The stretcher holds back its first sequence's input, so
                // this silence lasts until that sequence is ready. At 1x,
                // pulls far out of step with deliveries can still come up
                // short, since the fill trim never slows the tempo below 1.
                let silence = match tempo {
                    Some(_) => plan
                        .silence
                        .max((self.stretch.latency() as u32).saturating_sub(queued)),
                    None => plan.silence,
                };
                self.output.resize(silence as usize, [0, 0]);
            }
            let startup_silence = self.output.len();
            self.resampler.process(batch, plan.ratio, &mut self.output);
            let mut repeated = 0;
            if let Some(tempo) = tempo {
                // Startup silence passes as it is.
                self.stretched.clear();
                self.stretched
                    .extend_from_slice(&self.output[..startup_silence]);
                self.stretch
                    .process(&self.output[startup_silence..], tempo, &mut self.stretched);
                std::mem::swap(&mut self.output, &mut self.stretched);
            } else {
                if self.started && !short && self.behind(queued as usize, request) {
                    repeated = self.splicer.lengthen(&mut self.output);
                }
                self.splicer.played(&self.output);
            }
            #[cfg(test)]
            if let Some(interrupt) = self.before_enqueue.take() {
                interrupt(buffer);
            }
            let mut queue = buffer.queue.lock().unwrap();
            if queue.reset || !buffer.available() {
                // Never enqueue a conversion from before a device reset.
                self.health.unavailable_batches += 1;
                self.guest_silent();
                continue;
            }
            // Unlike an SDL stream, this queue contains only playable PCM.
            // A full pull can drain it exactly. Prime again only if the
            // callback missed frames, including during this conversion.
            if std::mem::take(&mut queue.short_since_delivery) {
                debug_assert!(queue.frames.is_empty());
                queue.frames.resize(Sound::TARGET_QUEUE as usize, [0, 0]);
                self.health.recovery_silence_frames += u64::from(Sound::TARGET_QUEUE);
            }
            // Keep the newest PCM at the hard limit. The callback may have
            // drained the queue during conversion. Even a single oversized
            // batch must fit without first growing the device queue.
            let capacity = Sound::MAX_QUEUE as usize;
            let skipped = self.output.len().saturating_sub(capacity);
            let incoming = &self.output[skipped..];
            let evicted = incoming.len().saturating_sub(capacity - queue.frames.len());
            queue.frames.drain(..evicted);
            queue.frames.extend(incoming);
            let dropped = skipped + evicted;
            queue.dropped_since_pull = queue.dropped_since_pull.saturating_add(dropped);
            self.health.batches += 1;
            self.health.repeated_frames += repeated as u64;
            self.health.dry_restarts += u64::from(plan.underrun);
            self.health.startup_silence_frames += startup_silence.saturating_sub(skipped) as u64;
            self.health.dropped_frames += dropped as u64;
            self.health.peak_frames = self.health.peak_frames.max(queue.frames.len() as u64);
            // A reopen can clear the queue after tempo selection or between
            // batches. Mark fast-forward sound under the lock that adds it.
            if self.movie {
                queue.source = Source::Movie;
            } else if tempo.is_some() {
                queue.source = Source::FastForward;
            }
            queue.active = true;
            buffer
                .low
                .store(queue.frames.len() < queue.last_request, Ordering::Relaxed);
            self.started = true;
        }
    }
}

struct Playback {
    buffer: Arc<AudioBuffer>,
    output: Vec<[i16; 2]>,
    /// The volume the last output ended with.
    gain: f32,
}

impl Playback {
    /// The next output, as loud as the player wants it.
    fn fill(&mut self, queue: &mut Queue, requested: usize) {
        self.buffer.pull(queue, requested, &mut self.output);
        let gain = self.buffer.gain();
        let last = std::mem::replace(&mut self.gain, gain);
        scale(&mut self.output, last, gain);
    }
}

/// Apply the volume, moving evenly from the old one to the new one, because
/// a jump clicks. Full volume leaves the samples as they are.
fn scale(output: &mut [[i16; 2]], from: f32, to: f32) {
    if from == 1.0 && to == 1.0 {
        return;
    }
    let step = (to - from) / output.len() as f32;
    for (index, frame) in output.iter_mut().enumerate() {
        let gain = from + step * (index + 1) as f32;
        *frame = frame.map(|sample| (f32::from(sample) * gain).round() as i16);
    }
}

impl AudioCallback<i16> for Playback {
    fn callback(&mut self, stream: &mut AudioStream, requested_samples: i32) {
        if !self.buffer.available() {
            return;
        }
        let buffer = Arc::clone(&self.buffer);
        let mut queue = buffer.queue.lock().unwrap();
        self.fill(&mut queue, (requested_samples.max(0) as usize) / 2);
        // SDL fills the remainder with silence if the producer is late.
        if !self.output.is_empty() && stream.put_data_i16(self.output.as_flattened()).is_err() {
            // A final pull can drain queued PCM after the guest goes silent.
            if queue.source != Source::Movie {
                queue.pulls.failed_writes += 1;
                queue.pulls.failed_write_frames += self.output.len() as u64;
            }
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

/// A reference to the libasound that SDL's ALSA driver loads.
#[cfg(target_os = "linux")]
struct Alsa(std::ptr::NonNull<sdl3::sys::loadso::SDL_SharedObject>);

#[cfg(target_os = "linux")]
impl Alsa {
    fn load() -> Option<Self> {
        // SAFETY: The name is a C string. SDL loads the same library, so
        // this adds a reference and runs no new initializers.
        let library = unsafe { sdl3::sys::loadso::SDL_LoadObject(c"libasound.so.2".as_ptr()) };
        std::ptr::NonNull::new(library).map(Self)
    }

    /// Free libasound's cached configuration and unused plugins. Both load
    /// again on next use.
    fn free_configuration(&self) {
        // SAFETY: The library stays loaded while `self` lives.
        let function = unsafe {
            sdl3::sys::loadso::SDL_LoadFunction(
                self.0.as_ptr(),
                c"snd_config_update_free_global".as_ptr(),
            )
        };
        if let Some(function) = function {
            // SAFETY: ALSA declares `int snd_config_update_free_global(void)`
            // and locks the configuration itself.
            unsafe {
                std::mem::transmute::<
                    unsafe extern "C" fn(),
                    unsafe extern "C" fn() -> std::ffi::c_int,
                >(function)();
            }
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for Alsa {
    fn drop(&mut self) {
        // SAFETY: `load` took this reference and nothing else releases it.
        unsafe { sdl3::sys::loadso::SDL_UnloadObject(self.0.as_ptr()) };
    }
}

/// SDL subsystem and stream lifetime stay on the application thread. SDL
/// owns its callback thread and migrates a default playback stream when able.
pub(crate) struct DeviceOutput {
    stream: Option<PlaybackStream>,
    retry_at: Instant,
    pulse_removal: Option<(SDL_AudioDeviceID, Instant)>,
    subsystem: Option<AudioSubsystem>,
    buffer: Arc<AudioBuffer>,
}

impl Drop for DeviceOutput {
    fn drop(&mut self) {
        self.disconnect();
        self.quit_subsystem();
    }
}

impl DeviceOutput {
    fn disconnect(&mut self) {
        self.buffer.available.store(false, Ordering::Relaxed);
        self.stream = None;
        self.buffer.clear();
        self.pulse_removal = None;
        if self
            .subsystem
            .as_ref()
            .is_some_and(|audio| matches!(audio.current_audio_driver(), "pulseaudio" | "pipewire"))
        {
            self.quit_subsystem();
        }
    }

    /// Shut the audio driver down, so that SDL selects one afresh.
    ///
    /// SDL 3.4 unloads libasound without freeing the configuration that the
    /// library caches, over 100 KiB each time. Without a usable device the
    /// player retries every second, so free it here.
    fn quit_subsystem(&mut self) {
        let Some(subsystem) = self.subsystem.take() else {
            return;
        };
        #[cfg(target_os = "linux")]
        if subsystem.current_audio_driver() == "alsa" {
            // Hold the library while SDL lets go of it. SDL has joined its
            // ALSA threads and closed its devices once the drop returns.
            let alsa = Alsa::load();
            drop(subsystem);
            if let Some(alsa) = alsa {
                alsa.free_configuration();
            }
            return;
        }
        drop(subsystem);
    }

    pub(crate) fn new(sdl: &Sdl, buffer: Arc<AudioBuffer>) -> Self {
        let mut output = Self {
            stream: None,
            retry_at: Instant::now(),
            pulse_removal: None,
            subsystem: sdl
                .audio()
                .inspect_err(|error| report_error!("audio: {error}"))
                .ok(),
            buffer,
        };
        output.open();
        output
    }

    pub(crate) fn event(&mut self, event: &Event) {
        let Event::AudioDeviceRemoved {
            iscapture: false,
            which,
            ..
        } = *event
        else {
            return;
        };
        let Some(stream) = &self.stream else { return };
        let Some(audio) = &self.subsystem else { return };
        let removed = SDL_AudioDeviceID(which);
        if stream
            .0
            .device_id()
            .is_some_and(|device| device.id() == removed)
            || Self::no_endpoints(audio)
        {
            self.disconnect();
        } else if audio.current_audio_driver() == "pulseaudio"
            && SDL_IsAudioDevicePhysical(removed)
            && Self::retained(removed)
        {
            // SDL 3.4 can keep pulling from a disconnected default while
            // other sinks remain listed on a dead Pulse connection. Allow
            // a live server time to migrate the stream and retire the ID.
            self.pulse_removal = Some((removed, Instant::now() + Duration::from_secs(1)));
        }
    }

    fn retained(id: SDL_AudioDeviceID) -> bool {
        // SDL accepts removed IDs and returns null for retired devices.
        // Never dereference, compare or keep the returned names.
        unsafe { !SDL_GetAudioDeviceName(id).is_null() }
    }

    fn no_endpoints(subsystem: &AudioSubsystem) -> bool {
        subsystem
            .audio_playback_device_ids()
            .is_ok_and(|ids| ids.is_empty())
    }

    pub(crate) fn poll(&mut self, sdl: &Sdl, now: Instant) {
        if let Some((id, _)) = self.pulse_removal.take_if(|(_, deadline)| now >= *deadline)
            && Self::retained(id)
        {
            self.disconnect();
        }
        if self.buffer.available() {
            return;
        }
        // A callback write failure marks the stream unusable. Detach it
        // here on the owner thread, outside the buffer and SDL locks.
        if self.stream.is_some() {
            self.disconnect();
        }
        if now >= self.retry_at {
            // Audio service startup may lag game startup. Keep the event pump
            // and controllers alive and report only the initial init failure.
            if self.subsystem.is_none() {
                self.subsystem = sdl.audio().ok();
            }
            self.open();
        }
    }

    fn open(&mut self) {
        self.try_open();
        // Linux can fall back to an empty PipeWire server or an unusable
        // ALSA default while Pulse is down. Let SDL select again after
        // unsuccessful opens, including drivers with no endpoints.
        if cfg!(target_os = "linux") && self.stream.is_none() {
            self.quit_subsystem();
        }
        self.retry_at = Instant::now() + Duration::from_secs(1);
    }

    fn try_open(&mut self) {
        let Some(subsystem) = &self.subsystem else {
            return;
        };
        if Self::no_endpoints(subsystem) {
            return;
        }
        let spec = AudioSpec {
            freq: Some(OUTPUT_RATE as i32),
            channels: Some(2),
            format: Some(AudioFormat::s16_sys()),
        };
        let playback = Playback {
            buffer: Arc::clone(&self.buffer),
            output: Vec::with_capacity(Sound::MAX_QUEUE as usize),
            gain: self.buffer.gain(),
        };
        self.stream = subsystem
            .default_playback_device()
            .open_playback_stream_with_callback(&spec, playback)
            .map(PlaybackStream)
            .and_then(|stream| {
                stream.0.resume()?;
                Ok(stream)
            })
            .inspect_err(|error| report_error!("open playback: {error}"))
            .ok();
        self.buffer
            .available
            .store(self.stream.is_some(), Ordering::Relaxed);
    }
}
