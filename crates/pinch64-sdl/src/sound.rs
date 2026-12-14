// SPDX-License-Identifier: GPL-3.0-or-later

use crate::diagnostic;
use pinch64_core::AudioBatch;
use pinch64_host as host;
use sdl3::audio::{AudioFormat, AudioSpec, AudioStreamOwner};
use sdl3::event::Event;
use sdl3::{AudioSubsystem, Sdl};
use std::io::Write as _;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

/// Host audio delivery: the output stream the desktop resamples guest PCM
/// into, and the counters it reports on exit.
#[derive(Clone, Copy, Debug)]
pub struct HostAudio {
    /// `unopened` until the guest first produces PCM, then `open`, or
    /// `unavailable` when the host could not open an output.
    pub output: &'static str,
    /// Output frames per second.
    pub rate: u32,
    /// Output frames SDL holds that the device has not taken, or `None` when
    /// there is no stream or SDL cannot say.
    pub queued_frames: Option<u32>,
    pub target_frames: u32,
    pub max_frames: u32,
    /// Output frames queued, including `silence_frames`.
    pub written_frames: u64,
    /// Silence queued to bring a starting or restarting queue to its target.
    pub silence_frames: u64,
    pub underruns: u64,
    /// Subset on the first delivery after a control pause.
    pub resume_underruns: u64,
    pub dropped_frames: u64,
    /// Writes that SDL refused; their output was lost.
    pub failed_writes: u64,
    /// Playback devices SDL lists, counted from its device events as of the
    /// last event pump; a driver without enumeration lists one default.
    pub playback_devices: u32,
    /// Playback devices SDL reported removed. SDL moves an open output to
    /// the new default device itself.
    pub devices_removed: u64,
    /// Open streams discarded on device or service loss. Later guest PCM
    /// drives recovery, which can still fail.
    pub outputs_lost: u64,
}

/// Host audio output. Opened when the guest first produces PCM, at
/// [`host::OUTPUT_RATE`]; guest PCM at any guest rate is resampled to it, so a
/// guest rate change continues the same stream without a gap. The conversion
/// ratio is steered by the measured queue (at most 0.5%) to hold about
/// [`Sound::TARGET_QUEUE`] of output, which absorbs drift between guest-time
/// pacing and the device clock without accumulating latency.
///
/// The stream is opened on SDL's default playback device. When the backend
/// reports a new default, SDL moves the stream there. When the default device
/// is removed, SDL holds the stream on a silent stand-in that consumes output
/// in real time until the backend reports a new default; while it does, the
/// counters here look like normal playback. If SDL cannot move the stream, it
/// stays on the old device; if that device is later removed, SDL reports the
/// stream's own device removed, and the desktop reopens it at the next guest
/// PCM. PulseAudio and PipeWire also release the connection on loss of
/// the last endpoint. PulseAudio gets one second to migrate when another
/// endpoint remains listed but SDL retains the removed device.
/// If the audio subsystem fails to initialize, PCM retries it at most
/// once per second. After initialization, a playback device appearing
/// allows another stream open attempt. On Linux a failed stream open also
/// schedules a fresh driver selection. The desktop reports the failure once.
pub struct Sound {
    /// The output stream, or `None` inside if the host could not open one.
    stream: Option<Option<AudioStreamOwner>>,
    // Drop the stream before its subsystem. A failed init cannot produce
    // playback device events, so retry on guest PCM after a host-time delay.
    audio: Option<AudioSubsystem>,
    retry_at: Instant,
    pulse_removal: Option<(u32, Instant)>,
    /// SDL's id for the stream's logical device, as its device events carry it.
    device: Option<u32>,
    dump: Option<std::io::BufWriter<std::fs::File>>,
    reported: bool,
    resampler: host::Resampler,
    steering: host::QueueSteering,
    /// Reused resampler output.
    output: Vec<[i16; 2]>,
    /// Whether output has been queued since the stream opened, was cleared or
    /// the guest went silent, so a queue below [`Sound::DRY_QUEUE`] afterwards
    /// is an underrun.
    started: bool,
    stats: SoundStats,
}

/// Producer-side estimate of whether another guest period would leave
/// less than the SDL dry threshold. No callback or device timing implied.
#[derive(Clone, Copy, Debug)]
pub struct AudioPressure {
    pub queued_frames: u32,
    pub period_frames: u32,
    pub imminent: bool,
}

impl AudioPressure {
    fn new(queued_frames: u32, period: Duration) -> Self {
        let frames = (period.as_nanos() * u128::from(host::OUTPUT_RATE)).div_ceil(1_000_000_000);
        let period_frames = u32::try_from(frames).unwrap_or(u32::MAX);
        Self {
            queued_frames,
            period_frames,
            imminent: queued_frames < period_frames.saturating_add(Sound::DRY_QUEUE),
        }
    }
}

/// Delivery policy for one batch, derived from the host PCM queue depth.
#[derive(Debug, PartialEq)]
pub struct QueuePlan {
    /// The queue ran dry although output had started: an underrun.
    pub underrun: bool,
    /// Silence to queue first, so a start or restart begins at the target.
    pub silence: u32,
    /// The resampling ratio.
    pub ratio: f64,
    /// Frames the queue can still take, or `None` when it cannot be measured.
    pub room: Option<usize>,
}

impl QueuePlan {
    /// `queued` is the SDL queue in output frames, `None` if the query
    /// failed: an unmeasurable queue is neither steered, bounded nor counted.
    /// `started` says output has been queued since the stream opened, was
    /// cleared or the guest went silent.
    pub fn new(queued: Option<u32>, started: bool, steering: host::QueueSteering) -> Self {
        let Some(queued) = queued else {
            return Self {
                underrun: false,
                silence: 0,
                ratio: 1.0,
                room: None,
            };
        };
        // SDL keeps a few resampler padding frames queued when the device
        // rate is not 48 kHz, so a starved stream never reads exactly empty.
        let dry = queued < Sound::DRY_QUEUE;
        Self {
            underrun: started && dry,
            // Starting, or restarting after the queue ran dry, begins with
            // silence up to the target, so steering need not refill it slowly.
            silence: if !started || dry {
                steering.target_frames.saturating_sub(queued)
            } else {
                0
            },
            ratio: steering.ratio(queued),
            room: Some(Sound::MAX_QUEUE.saturating_sub(queued) as usize),
        }
    }
}

/// Host output health over the run, reported on exit when not clean and to
/// control clients.
#[derive(Default)]
struct SoundStats {
    /// Deliveries (one per AI rate in a field) at which the queue had run dry
    /// although the guest had produced PCM in the previous field.
    underruns: u64,
    resume_underruns: u64,
    after_pause: bool,
    /// Output frames discarded because the queue was already at its bound.
    dropped_frames: u64,
    /// Output frames queued, including `silence_frames`.
    written_frames: u64,
    /// Silence queued to bring a starting or restarting queue to its target.
    silence_frames: u64,
    /// Writes to the stream that SDL refused; their output was lost.
    failed_writes: u64,
    /// Playback devices SDL lists, from its added and removed events as of
    /// the last event pump. SDL reports each device present at startup as
    /// added; a driver without enumeration lists one default device.
    playback_devices: u32,
    /// Playback devices SDL reported removed, such as an unplugged headset.
    devices_removed: u64,
    /// Open streams discarded on device or service loss.
    outputs_lost: u64,
}

impl SoundStats {
    fn delivery(&mut self, plan: &QueuePlan) {
        if plan.underrun {
            self.underruns += 1;
            if self.after_pause {
                self.resume_underruns += 1;
            }
        }
        // Even a healthy or unmeasurable first delivery ends the pause.
        self.after_pause = false;
    }
}

/// Whether an SDL audio device id names a physical device rather than a
/// logical one an application opened: SDL sets bit 1 for physical devices.
fn is_physical_device(id: u32) -> bool {
    id & 2 != 0
}

/// The SDL queue in output frames, or `None` if SDL cannot say. A queue too
/// large to count reads as full.
fn queued_frames(stream: &AudioStreamOwner) -> Option<u32> {
    stream
        .queued_bytes()
        .ok()
        .map(|bytes| u32::try_from(bytes / 4).unwrap_or(u32::MAX))
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            stream: None,
            device: None,
            audio: None,
            retry_at: Instant::now(),
            pulse_removal: None,
            dump: None,
            reported: false,
            resampler: host::Resampler::new(host::OUTPUT_RATE),
            steering: host::QueueSteering {
                target_frames: Self::TARGET_QUEUE,
                max_deviation: host::QueueSteering::DEFAULT_MAX_DEVIATION,
            },
            output: Vec::new(),
            started: false,
            stats: SoundStats::default(),
        }
    }
}

impl Sound {
    /// Sound output is optional. A requested diagnostic dump is independent
    /// of the SDL audio service and its errors remain fatal.
    pub fn with_dump(sdl: &Sdl, dump: Option<&Path>) -> Result<Self, String> {
        let dump = dump
            .map(|path| {
                host::create_output_stream(path)
                    .map(std::io::BufWriter::new)
                    .map_err(|e| format!("cannot create {}: {e}", path.display()))
            })
            .transpose()?;
        let audio = sdl
            .audio()
            .inspect_err(|e| diagnostic!("no audio output ({e}); continuing without sound"))
            .ok();
        Ok(Self {
            dump,
            reported: audio.is_none(),
            audio,
            retry_at: Instant::now() + Duration::from_secs(1),
            ..Self::default()
        })
    }

    /// Queue depth to hold, in output frames: 50 ms, three NTSC fields.
    pub const TARGET_QUEUE: u32 = host::OUTPUT_RATE / 20;
    /// Bound on queued output, in output frames: 250 ms. A host running
    /// ahead of the device (such as `--no-pacing`) drops new output here
    /// instead of growing the queue and its latency without limit.
    pub const MAX_QUEUE: u32 = host::OUTPUT_RATE / 4;
    /// A queue below this many frames has run dry: SDL's resampler holds up
    /// to 7 padding frames that never play until the stream is flushed.
    const DRY_QUEUE: u32 = 16;

    /// Mark the next delivery after a host pause without discarding queued
    /// audio or changing how a dry queue is refilled.
    pub fn resumed(&mut self) {
        self.stats.after_pause = self.started;
    }

    /// The guest produced no PCM this field. A queue that drains during a
    /// guest gap is a producer stall, not a host underrun, so the next output
    /// starts afresh instead of being counted.
    pub fn guest_silent(&mut self) {
        self.started = false;
        // The last input frames still in the resampler's window belong to
        // the audio before the gap; they must not play after its silence.
        self.resampler.reset();
    }

    /// Deliver one guest PCM batch to SDL and to any diagnostic dump.
    pub fn play(&mut self, sdl: &Sdl, batch: &AudioBatch) -> Result<(), String> {
        self.play_with_pressure(sdl, batch, None).map(|_| ())
    }

    /// Return the running queue's margin immediately before this delivery.
    /// Reuse the steering sample, adding no SDL query or callback work.
    pub fn play_with_pressure(
        &mut self,
        sdl: &Sdl,
        batch: &AudioBatch,
        period: Option<Duration>,
    ) -> Result<Option<AudioPressure>, String> {
        if batch.samples.is_empty() {
            self.guest_silent();
            return Ok(None);
        }
        if let Some(dump) = &mut self.dump {
            let bytes: Vec<u8> = batch
                .samples
                .as_flattened()
                .iter()
                .flat_map(|s| s.to_le_bytes())
                .collect();
            dump.write_all(&bytes)
                .map_err(|e| format!("cannot write the audio dump: {e}"))?;
        }
        if self.pulse_removal.is_some() {
            self.check_migration(Instant::now());
        }
        // Linux may select an unusable fallback (e.g. ALSA without a
        // card) while the sound server is down. That backend won't see
        // the server return. Retry driver selection after a failed open.
        if cfg!(target_os = "linux")
            && matches!(self.stream, Some(None))
            && self.audio.is_some()
            && Instant::now() >= self.retry_at
        {
            self.service_lost();
        }
        if self.audio.is_none() {
            if Instant::now() < self.retry_at {
                self.stream = Some(None);
                return Ok(None);
            }
            self.stats.playback_devices = 0;
            self.audio = sdl.audio().ok();
            self.retry_at = Instant::now() + Duration::from_secs(1);
            self.stream = None;
        }
        if self.stream.is_none() {
            let spec = AudioSpec {
                freq: Some(host::OUTPUT_RATE as i32),
                channels: Some(2),
                format: Some(AudioFormat::s16_sys()),
            };
            let opened = self
                .audio
                .as_ref()
                .ok_or_else(|| "no audio subsystem".to_owned())
                .and_then(|audio| {
                    let stream = audio
                        .default_playback_device()
                        .open_device_stream(Some(&spec))
                        .map_err(|e| e.to_string())?;
                    stream.resume().map_err(|e| e.to_string())?;
                    Ok(stream)
                });
            let stream = opened
                .inspect_err(|e| {
                    if !std::mem::replace(&mut self.reported, true) {
                        diagnostic!("cannot open audio output ({e}); continuing without sound");
                    }
                })
                .ok();
            if stream.is_none() {
                self.retry_at = Instant::now() + Duration::from_secs(1);
            }
            self.device = stream
                .as_ref()
                .and_then(|stream| stream.device_id())
                .map(|id| id.id().0);
            self.stream = Some(stream);
        }
        let Some(Some(stream)) = &self.stream else {
            return Ok(None);
        };
        let queued = queued_frames(stream);
        let plan = QueuePlan::new(queued, self.started, self.steering);
        let pressure = if self.started {
            queued
                .zip(period)
                .map(|(frames, period)| AudioPressure::new(frames, period))
        } else {
            None
        };
        self.stats.delivery(&plan);
        self.output.clear();
        self.output.resize(plan.silence as usize, [0, 0]);
        self.resampler.process(batch, plan.ratio, &mut self.output);
        if let Some(room) = plan.room
            && self.output.len() > room
        {
            self.stats.dropped_frames += (self.output.len() - room) as u64;
            self.output.truncate(room);
        }
        if self.output.is_empty() {
            return Ok(pressure);
        }
        // Like a device that does not open, a failed write costs only sound; the
        // requested audio dump above stays a hard error.
        match stream.put_data_i16(self.output.as_flattened()) {
            Ok(()) => {
                self.started = true;
                self.stats.written_frames += self.output.len() as u64;
                self.stats.silence_frames += self.output.len().min(plan.silence as usize) as u64;
            }
            Err(e) => {
                self.stats.failed_writes += 1;
                if !std::mem::replace(&mut self.reported, true) {
                    diagnostic!("audio output failed ({e}); continuing without sound");
                }
            }
        }
        Ok(pressure)
    }

    /// Note a playback device appearing or disappearing. An output that could
    /// not open is retried at the next PCM once a device appears. An open
    /// output normally follows the default device inside SDL; if SDL instead
    /// reports the output's own device removed, it is left behind on a device
    /// that plays nothing, so it is closed and reopened at the next PCM.
    pub fn event(&mut self, event: &Event) {
        match *event {
            Event::AudioDeviceAdded {
                iscapture: false,
                which,
                ..
            } if is_physical_device(which) => {
                self.stats.playback_devices = self
                    .listed_devices()
                    .unwrap_or_else(|| self.stats.playback_devices.saturating_add(1));
                if matches!(self.stream, Some(None)) {
                    self.stream = None;
                }
            }
            Event::AudioDeviceRemoved {
                iscapture: false,
                which,
                ..
            } => {
                if is_physical_device(which) {
                    let listed = self.listed_devices();
                    self.stats.playback_devices =
                        listed.unwrap_or_else(|| self.stats.playback_devices.saturating_sub(1));
                    self.stats.devices_removed += 1;
                    // SDL can keep consuming PCM on a silent stand-in after
                    // the sound service exits. A live replacement endpoint
                    // still allows SDL to migrate the default stream.
                    if listed == Some(0)
                        && self.audio.as_ref().is_some_and(|audio| {
                            matches!(audio.current_audio_driver(), "pulseaudio" | "pipewire")
                        })
                    {
                        self.service_lost();
                    } else if self.retained_pulse_device(which) {
                        // A live Pulse server can move the stream and retire
                        // this ID. A dead one may still list other outputs.
                        self.pulse_removal = Some((which, Instant::now() + Duration::from_secs(1)));
                    }
                } else if self.stream.is_some() && self.device == Some(which) {
                    self.lost();
                }
            }
            _ => {}
        }
    }

    // The event pump can still hold an add from a retired subsystem.
    // Reconcile with SDL on hotplug, never on a status query or every field.
    fn listed_devices(&self) -> Option<u32> {
        self.audio
            .as_ref()?
            .audio_playback_device_ids()
            .ok()
            .map(|ids| ids.len() as u32)
    }

    fn retained_pulse_device(&self, id: u32) -> bool {
        self.audio.as_ref().is_some_and(|audio| {
            audio.current_audio_driver() == "pulseaudio"
                && audio.audio_playback_device_name(id).is_ok()
        })
    }

    fn check_migration(&mut self, now: Instant) {
        if let Some((id, _)) = self.pulse_removal.take_if(|(_, deadline)| now >= *deadline)
            && self.retained_pulse_device(id)
        {
            self.service_lost();
        }
    }

    fn service_lost(&mut self) {
        self.pulse_removal = None;
        self.stats.playback_devices = 0;
        if matches!(self.stream, Some(Some(_))) {
            self.lost();
        }
        // Release the dead connection after its stream. Later PCM can
        // initialize SDL again even if no further device event arrives.
        self.audio = None;
        self.retry_at = Instant::now();
    }

    /// Drop the lost stream and its queue so the next PCM tries the default
    /// device afresh.
    fn lost(&mut self) {
        self.stream = None;
        self.device = None;
        self.resampler.reset();
        self.started = false;
        self.stats.outputs_lost += 1;
        // A reopen that fails is reported, so this is not the last word.
        self.reported = false;
        diagnostic!("audio output device removed; reopening at the next guest audio");
    }

    /// Drop queued output, so a reset or restore does not play the old timeline.
    pub fn clear(&mut self) {
        if let Some(Some(stream)) = &self.stream {
            let _ = stream.clear();
        }
        self.resampler.reset();
        self.started = false;
    }

    /// Observe host delivery and query the current SDL queue depth.
    pub fn host_audio(&self) -> HostAudio {
        let (output, queued_frames) = match &self.stream {
            None => ("unopened", None),
            Some(None) => ("unavailable", None),
            Some(Some(stream)) => ("open", queued_frames(stream)),
        };
        HostAudio {
            output,
            rate: host::OUTPUT_RATE,
            queued_frames,
            target_frames: self.steering.target_frames,
            max_frames: Self::MAX_QUEUE,
            written_frames: self.stats.written_frames,
            silence_frames: self.stats.silence_frames,
            underruns: self.stats.underruns,
            resume_underruns: self.stats.resume_underruns,
            dropped_frames: self.stats.dropped_frames,
            failed_writes: self.stats.failed_writes,
            playback_devices: if self.audio.is_some() {
                self.stats.playback_devices
            } else {
                0
            },
            devices_removed: self.stats.devices_removed,
            outputs_lost: self.stats.outputs_lost,
        }
    }

    /// Finish the dump, and with `play_out` let queued output play for at
    /// most two seconds before exit.
    pub fn drain_if(&mut self, play_out: bool) -> Result<(), String> {
        if let Some(dump) = &mut self.dump {
            dump.flush()
                .map_err(|e| format!("cannot write the audio dump: {e}"))?;
        }
        let SoundStats {
            underruns,
            dropped_frames,
            ..
        } = self.stats;
        if underruns > 0 || dropped_frames > 0 {
            diagnostic!(
                "audio output: {underruns} underruns, {dropped_frames} frames dropped at the queue bound"
            );
        }
        if self.stats.resume_underruns > 0 {
            diagnostic!(
                "audio output: {} of those underruns were on resume",
                self.stats.resume_underruns
            );
        }
        if !play_out {
            return Ok(());
        }
        let Some(Some(stream)) = &self.stream else {
            return Ok(());
        };
        let _ = stream.flush();
        let deadline = Instant::now() + Duration::from_secs(2);
        while stream.queued_bytes().is_ok_and(|n| n > 0) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_pcm_retries_failed_audio_initialization() {
        // SDL driver hints and main-thread ownership are process-global.
        const CHILD: &str = "PINCH64_TEST_AUDIO_RETRY";
        if std::env::var_os(CHILD).is_none() {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "sound::tests::guest_pcm_retries_failed_audio_initialization",
                ])
                .env(CHILD, "1")
                .env("SDL_AUDIO_DRIVER", "pinch64-no-such-driver")
                .output()
                .unwrap();
            assert!(child.status.success(), "{child:?}");
            assert!(
                String::from_utf8_lossy(&child.stdout).contains("1 passed"),
                "{child:?}"
            );
            return;
        }
        let sdl = sdl3::init().unwrap();
        let mut sound = Sound::with_dump(&sdl, None).unwrap();
        let batch = AudioBatch {
            clock_hz: host::OUTPUT_RATE,
            clocks_per_sample: 1,
            samples: vec![[123, -456]; 128],
            incomplete: false,
        };
        assert!(sound.audio.is_none());
        sound.retry_at = Instant::now();
        let before = Instant::now();
        sound.play(&sdl, &batch).unwrap();
        assert!(sound.retry_at >= before + Duration::from_secs(1));
        assert_eq!(sound.host_audio().output, "unavailable");

        #[cfg(target_os = "linux")]
        {
            // The driver loads, but its output is a directory. It cannot
            // notify the desktop when a different driver becomes usable.
            for (key, value) in [
                ("SDL_AUDIO_DISK_OUTPUT_FILE", "."),
                ("SDL_AUDIO_DRIVER", "disk"),
            ] {
                assert!(sdl3::hint::set_with_priority(
                    key,
                    value,
                    &sdl3::hint::Hint::Override
                ));
            }
            sound.retry_at = Instant::now();
            let before = Instant::now();
            sound.play(&sdl, &batch).unwrap();
            assert_eq!(sound.audio.as_ref().unwrap().current_audio_driver(), "disk");
            assert_eq!(sound.host_audio().output, "unavailable");
            assert!(sound.retry_at >= before + Duration::from_secs(1));
        }

        assert!(sdl3::hint::set_with_priority(
            "SDL_AUDIO_DRIVER",
            "dummy",
            &sdl3::hint::Hint::Override,
        ));
        sound.retry_at = Instant::now() + Duration::from_secs(60);
        sound.play(&sdl, &batch).unwrap();
        assert_eq!(sound.host_audio().output, "unavailable");
        sound.retry_at = Instant::now();
        sound.play(&sdl, &batch).unwrap();
        let stats = sound.host_audio();
        assert_eq!(stats.output, "open");
        assert!(stats.written_frames > stats.silence_frames);
        assert_eq!(stats.underruns, 0);

        // A retired device after the migration deadline leaves playback
        // alone. A service loss must instead release even an open stream.
        let deadline = Instant::now();
        sound.pulse_removal = Some((PHYSICAL, deadline));
        sound.check_migration(deadline - Duration::from_millis(1));
        assert!(sound.pulse_removal.is_some());
        sound.check_migration(deadline);
        assert!(sound.pulse_removal.is_none());
        assert_eq!(sound.host_audio().output, "open");
        sound.stats.playback_devices = 2;
        sound.service_lost();
        assert!(sound.audio.is_none());
        assert!(sound.device.is_none());
        assert!(!sound.started);
        assert_eq!(sound.host_audio().playback_devices, 0);
        assert_eq!(sound.host_audio().outputs_lost, 1);
        sound.event(&device(true, false));
        assert_eq!(sound.host_audio().playback_devices, 0);
        sound.play(&sdl, &batch).unwrap();
        sound.event(&device(true, false));
        sound.event(&device(true, false));
        let resumed = sound.host_audio();
        assert_eq!(resumed.playback_devices, 1);
        assert_eq!(resumed.output, "open");
        assert_eq!(resumed.underruns, 0);
        assert!(resumed.silence_frames > stats.silence_frames);
        assert!(
            resumed.written_frames - stats.written_frames
                > resumed.silence_frames - stats.silence_frames
        );
    }

    fn steering() -> host::QueueSteering {
        Sound::default().steering
    }

    #[test]
    fn pressure_reserves_padding_and_rounds_partial_frames_up() {
        let pal = Duration::from_millis(20);
        assert!(!AudioPressure::new(976, pal).imminent);
        assert!(AudioPressure::new(975, pal).imminent);
        assert!(AudioPressure::new(976, pal + Duration::from_nanos(1)).imminent);
        assert!(AudioPressure::new(0, pal).imminent);
    }

    #[test]
    fn a_first_batch_starts_at_the_target_without_an_underrun() {
        let plan = QueuePlan::new(Some(0), false, steering());
        assert!(!plan.underrun);
        assert_eq!(plan.silence, Sound::TARGET_QUEUE);
        assert_eq!(plan.room, Some(Sound::MAX_QUEUE as usize));
    }

    #[test]
    fn a_dry_queue_after_output_is_an_underrun_and_refills() {
        // Seven padding frames are what SDL keeps off 48 kHz devices.
        let plan = QueuePlan::new(Some(7), true, steering());
        assert!(plan.underrun);
        assert_eq!(plan.silence, Sound::TARGET_QUEUE - 7);
        assert!(plan.ratio > 1.0);
    }

    #[test]
    fn only_the_first_delivery_after_idle_can_be_a_resume_underrun() {
        let mut sound = Sound {
            started: true,
            ..Sound::default()
        };
        let dry = QueuePlan::new(Some(7), true, steering());
        sound.resumed();
        sound.stats.delivery(&dry);
        sound.stats.delivery(&dry);
        for depth in [None, Some(Sound::TARGET_QUEUE)] {
            sound.resumed();
            sound
                .stats
                .delivery(&QueuePlan::new(depth, true, steering()));
            sound.stats.delivery(&dry);
        }
        let stats = sound.host_audio();
        assert_eq!(stats.underruns, 4);
        assert_eq!(stats.resume_underruns, 1);
    }

    #[test]
    fn a_healthy_queue_gets_no_silence_and_is_bounded() {
        let plan = QueuePlan::new(Some(Sound::TARGET_QUEUE), true, steering());
        assert_eq!(
            plan,
            QueuePlan {
                underrun: false,
                silence: 0,
                ratio: 1.0,
                room: Some((Sound::MAX_QUEUE - Sound::TARGET_QUEUE) as usize),
            }
        );
        let full = QueuePlan::new(Some(Sound::MAX_QUEUE + 10), true, steering());
        assert_eq!(full.room, Some(0));
        assert!(full.ratio < 1.0);
    }

    #[test]
    fn an_unmeasurable_queue_is_left_alone() {
        let plan = QueuePlan::new(None, true, steering());
        assert_eq!(
            plan,
            QueuePlan {
                underrun: false,
                silence: 0,
                ratio: 1.0,
                room: None,
            }
        );
    }

    /// A physical playback device id, as SDL assigns them: bit 0 playback,
    /// bit 1 physical.
    const PHYSICAL: u32 = (5 << 2) | 3;
    /// A logical playback device id, such as the desktop's own stream.
    const LOGICAL: u32 = (6 << 2) | 1;

    fn device(added: bool, iscapture: bool) -> Event {
        device_id(added, iscapture, PHYSICAL)
    }

    fn device_id(added: bool, iscapture: bool, which: u32) -> Event {
        if added {
            Event::AudioDeviceAdded {
                timestamp: 0,
                which,
                iscapture,
            }
        } else {
            Event::AudioDeviceRemoved {
                timestamp: 0,
                which,
                iscapture,
            }
        }
    }

    #[test]
    fn a_removed_output_device_is_dropped_and_reopened() {
        // `Some(None)` stands in for an open stream, which needs SDL.
        let mut sound = Sound {
            stream: Some(None),
            device: Some(LOGICAL),
            started: true,
            reported: true,
            ..Sound::default()
        };
        // Another application's logical device is no concern of ours.
        sound.event(&device_id(false, false, LOGICAL + 4));
        assert!(sound.stream.is_some());
        assert_eq!(sound.stats.devices_removed, 0);
        sound.event(&device_id(false, false, LOGICAL));
        assert!(
            sound.stream.is_none(),
            "the next PCM opens the default device"
        );
        assert_eq!(sound.device, None);
        assert!(!sound.started, "the reopened queue starts from silence");
        assert!(!sound.reported, "a failed reopen is reported");
        assert_eq!(sound.stats.outputs_lost, 1);
        assert_eq!(sound.stats.devices_removed, 0, "not a physical device");
        assert_eq!(sound.stats.playback_devices, 0);
    }

    #[test]
    fn playback_device_events_are_counted_and_capture_ignored() {
        let mut sound = Sound::default();
        sound.event(&device(true, false));
        sound.event(&device(true, false));
        sound.event(&device(true, true));
        sound.event(&device(false, true));
        sound.event(&device(false, false));
        assert_eq!(sound.stats.playback_devices, 1);
        assert_eq!(sound.stats.devices_removed, 1);
        // A removal SDL reports before its addition never wraps the count.
        let mut early = Sound::default();
        early.event(&device(false, false));
        assert_eq!(early.stats.playback_devices, 0);
        assert_eq!(early.stats.devices_removed, 1);
    }

    #[test]
    fn an_unavailable_output_is_retried_when_a_playback_device_appears() {
        let mut sound = Sound {
            stream: Some(None),
            ..Sound::default()
        };
        sound.event(&device(true, true));
        assert!(
            matches!(sound.stream, Some(None)),
            "a capture device is no output"
        );
        sound.event(&device(false, false));
        assert!(matches!(sound.stream, Some(None)));
        sound.event(&device(true, false));
        assert!(
            sound.stream.is_none(),
            "the next PCM opens the output again"
        );
        assert_eq!(sound.host_audio().output, "unopened");
    }

    #[test]
    fn a_guest_gap_restarts_from_silence_without_the_old_tail() {
        let mut sound = Sound::default();
        let batch = AudioBatch {
            clock_hz: host::OUTPUT_RATE,
            clocks_per_sample: 1,
            samples: vec![[1_000, 1_000]; 8],
            incomplete: false,
        };
        let mut output = Vec::new();
        sound.resampler.process(&batch, 1.0, &mut output);
        sound.guest_silent();
        output.clear();
        let after = AudioBatch {
            samples: vec![[2_000, 2_000]; 4],
            ..batch
        };
        sound.resampler.process(&after, 1.0, &mut output);
        // Two frames of resampler delay, now silence rather than 1,000s.
        assert_eq!(output, [[0, 0], [0, 0], [2_000, 2_000], [2_000, 2_000]]);
    }
}
