// SPDX-License-Identifier: GPL-3.0-or-later

//! Host audio output support: resampling guest PCM to one fixed output rate
//! and steering that rate by the adapter's measured queue occupancy.
//!
//! The guest's AI produces PCM at `clock_hz / clocks_per_sample`, which games
//! change at run time and which never exactly matches the host's audio clock.
//! An adapter that hands each guest rate straight to its audio device must
//! reopen the device on every rate change, losing queued output, and cannot
//! correct drift between the guest-time pacing and the device clock, so its
//! queue slowly grows (latency) or empties (gaps).
//!
//! [`Resampler`] converts to one output rate and keeps its phase and history
//! across batches and rate changes, so the output stays continuous.
//! [`QueueSteering`] nudges the conversion ratio by at most a small, inaudible
//! amount to hold the adapter's queue near a target (the "dynamic rate
//! control" scheme of H.-K. Arntzen, *Dynamic Rate Control for Retro Game
//! Emulators*, 2012, used by RetroArch). Neither changes guest time or guest
//! PCM: they act only on the host copy, after the guest produced it.
//!
//! Interpolation is 4-point Catmull-Rom (cubic Hermite). Guest rates are at or
//! below common device rates in practice, so no anti-alias filter is applied
//! when the ratio is near one; a guest rate far above the output rate aliases.

use pinch64_core::AudioBatch;

/// The output rate adapters open their device at. SDL and most devices run
/// natively at 48 kHz, so the device needs no second conversion.
pub const OUTPUT_RATE: u32 = 48_000;

/// Converts guest PCM batches, at any guest rate, to one output rate.
#[derive(Clone, Debug)]
pub struct Resampler {
    output_rate: f64,
    /// The last four input frames, oldest first. Output is interpolated
    /// between `window[1]` and `window[2]`.
    window: [[f32; 2]; 4],
    /// Position of the next output frame after `window[1]`, in input frames.
    phase: f64,
    /// Input frames per output frame at the last conversion.
    step: f64,
}

impl Resampler {
    /// A resampler that starts from silence.
    pub fn new(output_rate: u32) -> Self {
        assert!(output_rate > 0, "the output rate must be nonzero");
        Self {
            output_rate: f64::from(output_rate),
            window: [[0.0; 2]; 4],
            phase: 0.0,
            step: 1.0,
        }
    }

    /// Forget history and phase, as after a reset: the next
    /// batch starts a new timeline from silence.
    pub fn reset(&mut self) {
        self.window = [[0.0; 2]; 4];
        self.phase = 0.0;
        self.step = 1.0;
    }

    /// Save the interpolation history and clock for exact frontend replay.
    /// Input samples are i16 values represented exactly in the f32 window.
    pub fn checkpoint(&self) -> [u8; 40] {
        let mut bytes = [0; 40];
        bytes[..4].copy_from_slice(&(self.output_rate as u32).to_le_bytes());
        bytes[4..12].copy_from_slice(&self.phase.to_le_bytes());
        bytes[12..20].copy_from_slice(&self.step.to_le_bytes());
        for (dst, &sample) in bytes[20..36]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(self.window.iter().flatten())
        {
            dst.copy_from_slice(&(sample as i16).to_le_bytes());
        }
        let checksum = crc32fast::hash(&bytes[..36]);
        bytes[36..].copy_from_slice(&checksum.to_le_bytes());
        bytes
    }

    /// Decode a checkpoint at the same output rate. The next conversion
    /// rescales the phase by the old step, so neither may be non-finite.
    pub fn from_checkpoint(output_rate: u32, bytes: &[u8; 40]) -> Option<Self> {
        if output_rate == 0
            || bytes[..4] != output_rate.to_le_bytes()
            || bytes[36..] != crc32fast::hash(&bytes[..36]).to_le_bytes()
        {
            return None;
        }
        let phase = f64::from_le_bytes(bytes[4..12].try_into().unwrap());
        let step = f64::from_le_bytes(bytes[12..20].try_into().unwrap());
        // The last addition can round up at 1.0 before we subtract
        // one input frame. Bound that allowance even for tiny steps.
        if !step.is_normal()
            || step <= 0.0
            || !(0.0..=step + f64::EPSILON.min(step)).contains(&phase)
        {
            return None;
        }
        let mut result = Self::new(output_rate);
        result.phase = phase;
        result.step = step;
        for (sample, src) in result
            .window
            .iter_mut()
            .flatten()
            .zip(bytes[20..36].as_chunks::<2>().0)
        {
            *sample = f32::from(i16::from_le_bytes(*src));
        }
        Some(result)
    }

    /// Append `batch` resampled to the output rate onto `output`. `ratio`
    /// scales the number of output frames: above 1 produces more (fills an
    /// adapter queue), below 1 fewer. Across a rate or ratio change the
    /// distance to the next sample stays the same in output frames.
    /// Empty batches and invalid conversion rates are skipped.
    pub fn process(&mut self, batch: &AudioBatch, ratio: f64, output: &mut Vec<[i16; 2]>) {
        if batch.samples.is_empty() || batch.clock_hz == 0 || batch.clocks_per_sample == 0 {
            return;
        }
        let input_rate = f64::from(batch.clock_hz) / f64::from(batch.clocks_per_sample);
        let step = input_rate / (self.output_rate * ratio);
        if !step.is_finite() || step <= 0.0 {
            return;
        }
        if step != self.step {
            // Convert the remainder to output frames, then back to input
            // frames at the new step. Leave fixed-rate batches bit-exact.
            self.phase = self.phase / self.step * step;
            self.step = step;
        }
        output.reserve((batch.samples.len() as f64 / step) as usize + 1);
        for &[left, right] in &batch.samples {
            self.window.rotate_left(1);
            self.window[3] = [f32::from(left), f32::from(right)];
            while self.phase < 1.0 {
                output.push(self.interpolate(self.phase as f32));
                self.phase += step;
            }
            self.phase -= 1.0;
        }
    }

    fn interpolate(&self, t: f32) -> [i16; 2] {
        let [x0, x1, x2, x3] = self.window;
        let channel = |c: usize| {
            let (p0, p1, p2, p3) = (x0[c], x1[c], x2[c], x3[c]);
            let a = 0.5 * (p3 - p0) + 1.5 * (p1 - p2);
            let b = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
            let d = 0.5 * (p2 - p0);
            let y = ((a * t + b) * t + d) * t + p1;
            // `as` saturates, so overshoot past full scale clips.
            y.round() as i16
        };
        [channel(0), channel(1)]
    }
}

/// Chooses the resampling ratio from the adapter's queued output.
#[derive(Clone, Copy, Debug)]
pub struct QueueSteering {
    /// The queue depth to hold, in output frames.
    pub target_frames: u32,
    /// The largest relative change of the ratio from 1.
    pub max_deviation: f64,
}

impl QueueSteering {
    /// At most 0.5%: a pitch change of under nine cents, below what listeners
    /// notice, yet far more than any device clock's error.
    pub const DEFAULT_MAX_DEVIATION: f64 = 0.005;

    /// The ratio for a queue holding `queued_frames`: 1 at the target, up to
    /// `1 + max_deviation` when empty, down to `1 - max_deviation` at twice
    /// the target or more.
    pub fn ratio(&self, queued_frames: u32) -> f64 {
        let target = f64::from(self.target_frames.max(1));
        let error = ((target - f64::from(queued_frames)) / target).clamp(-1.0, 1.0);
        1.0 + self.max_deviation * error
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(rate: u32, samples: Vec<[i16; 2]>) -> AudioBatch {
        // A clock of `rate` with one clock per sample gives exactly `rate` Hz.
        AudioBatch {
            clock_hz: rate,
            clocks_per_sample: 1,
            samples,
            incomplete: false,
        }
    }

    #[test]
    fn checkpoint_preserves_a_rate_transition_and_rejects_invalid_clocks() {
        let mut live = Resampler::new(OUTPUT_RATE);
        let first = batch(
            32000,
            vec![[i16::MIN, i16::MAX], [1, -2], [3, 4], [-5, 6], [7, 8]],
        );
        live.process(&first, 1.0, &mut Vec::new());
        let bytes = live.checkpoint();
        assert!(Resampler::from_checkpoint(44100, &bytes).is_none());
        let mut restored = Resampler::from_checkpoint(OUTPUT_RATE, &bytes).unwrap();
        let next = batch(22050, vec![[9, 10]; 8]);
        let mut expected = Vec::new();
        let mut actual = Vec::new();
        live.process(&next, 1.0, &mut expected);
        restored.process(&next, 1.0, &mut actual);
        assert_eq!(actual, expected);

        for (step, phase) in [
            (0.0, 0.0),
            (f64::INFINITY, 0.0),
            (1.0, f64::NAN),
            (0.5, 1.0),
        ] {
            live.step = step;
            live.phase = phase;
            assert!(Resampler::from_checkpoint(OUTPUT_RATE, &live.checkpoint()).is_none());
        }
    }

    #[test]
    fn equal_rates_reproduce_the_input_two_frames_late() {
        let input: Vec<[i16; 2]> = (0..100).map(|n| [n * 100, -n * 50]).collect();
        let mut resampler = Resampler::new(48_000);
        let mut output = Vec::new();
        resampler.process(&batch(48_000, input.clone()), 1.0, &mut output);
        assert_eq!(output.len(), input.len());
        // The window starts with silence; t = 0 lands on window[1], so output
        // n is input n - 2.
        assert_eq!(output[..2], [[0, 0], [0, 0]]);
        assert_eq!(output[2..], input[..98]);
    }

    #[test]
    fn output_length_follows_the_rate_and_ratio() {
        let input = vec![[0, 0]; 32_000];
        for (ratio, expected) in [(1.0, 48_000.0), (1.005, 48_240.0), (0.995, 47_760.0)] {
            let mut resampler = Resampler::new(48_000);
            let mut output = Vec::new();
            resampler.process(&batch(32_000, input.clone()), ratio, &mut output);
            assert!(
                (output.len() as f64 - expected).abs() <= 1.0,
                "ratio {ratio}: {} frames",
                output.len()
            );
        }
    }

    #[test]
    fn splitting_a_batch_does_not_change_the_output() {
        let input: Vec<[i16; 2]> = (0..997i32)
            .map(|n| [((n * 37) % 2000 - 1000) as i16, (n % 300) as i16])
            .collect();
        let mut whole = Vec::new();
        Resampler::new(48_000).process(&batch(22_050, input.clone()), 1.0, &mut whole);
        let mut resampler = Resampler::new(48_000);
        let mut parts = Vec::new();
        for chunk in input.chunks(61) {
            resampler.process(&batch(22_050, chunk.to_vec()), 1.0, &mut parts);
        }
        assert_eq!(whole, parts);
    }

    #[test]
    fn a_sine_keeps_its_frequency_and_amplitude() {
        // 1 kHz at 32 kHz in, 48 kHz out: 48 output frames per cycle.
        let input: Vec<[i16; 2]> = (0..3200)
            .map(|n| {
                let v = (f64::from(n) * std::f64::consts::TAU / 32.0).sin() * 10_000.0;
                [v as i16, -(v as i16)]
            })
            .collect();
        let mut output = Vec::new();
        Resampler::new(48_000).process(&batch(32_000, input), 1.0, &mut output);
        // Compare with the ideal 1 kHz sine, delayed two input frames.
        let mut worst = 0f64;
        for (m, frame) in output.iter().enumerate().skip(96) {
            let t = m as f64 / 48_000.0 - 2.0 / 32_000.0;
            let ideal = (t * 1_000.0 * std::f64::consts::TAU).sin() * 10_000.0;
            worst = worst.max((f64::from(frame[0]) - ideal).abs());
            assert_eq!(frame[1], -frame[0]);
        }
        // Catmull-Rom's own error on a sine sampled 32 times per cycle is
        // about 1.2 at this amplitude, plus about 1.2 from truncating the input
        // (through the interpolation weights) and 0.5 from rounding the output. Linear interpolation errs by about
        // 43 here, so this bound also checks the cubic terms.
        assert!(worst < 4.0, "worst error {worst}");
    }

    #[test]
    fn halving_the_rate_keeps_every_other_frame() {
        // 96 kHz to 48 kHz: step 2 lands on whole input frames, so output n is
        // input 2n - 2 (two frames of initial silence delay).
        let input: Vec<[i16; 2]> = (0..200).map(|n| [n, -n]).collect();
        let mut output = Vec::new();
        Resampler::new(48_000).process(&batch(96_000, input.clone()), 1.0, &mut output);
        assert_eq!(output.len(), 100);
        assert_eq!(output[0], [0, 0]);
        for (n, frame) in output.iter().enumerate().skip(1) {
            assert_eq!(*frame, input[2 * n - 2], "frame {n}");
        }
    }

    #[test]
    fn a_rate_change_continues_without_a_gap_or_jump() {
        // A constant level across a rate change stays constant: no silence and
        // no restart from the window's initial zeros.
        let mut resampler = Resampler::new(48_000);
        let mut output = Vec::new();
        resampler.process(&batch(32_000, vec![[5_000, 5_000]; 400]), 1.0, &mut output);
        let before = output.len();
        resampler.process(&batch(22_050, vec![[5_000, 5_000]; 400]), 1.0, &mut output);
        assert!(output.len() > before);
        assert!(output[8..].iter().all(|&frame| frame == [5_000, 5_000]));
    }

    #[test]
    fn a_rate_change_keeps_the_next_output_instant_on_a_ramp() {
        // Four frames at 36 kHz span 5 1/3 output periods, leaving 2/3
        // until the next sample. At 18 kHz that's 1/4 of an input frame.
        // In reverse the remaining 1/3 period also becomes 1/4 frame.
        for (from, to, expected) in [
            (36_000, 18_000, &[[325, -325], [363, -363]][..]),
            (18_000, 36_000, &[[325, -325]][..]),
        ] {
            let mut resampler = Resampler::new(48_000);
            let mut output = Vec::new();
            let ramp = (1..=4).map(|n| [100 * n, -100 * n]).collect();
            resampler.process(&batch(from, ramp), 1.0, &mut output);
            output.clear();
            // The cubic window now interpolates from 300 to 400.
            resampler.process(&batch(to, vec![[500, -500]]), 1.0, &mut output);
            assert_eq!(output, expected, "{from} to {to}");
        }
    }

    fn check_duration(clock: u32, frames: usize, rates: [(u16, u32); 2]) {
        let mut input = batch(clock, vec![[0, 0]; frames]);
        let mut resampler = Resampler::new(48_000);
        let mut output = Vec::new();
        // Count instants starting at zero and strictly before the end of
        // each prefix. None of these endpoints is exactly on a sample.
        let denominator = u64::from(clock) * 1000;
        let mut duration = 0_u64;
        for (divisor, per_mille) in rates.into_iter().cycle().take(200) {
            input.clocks_per_sample = divisor;
            resampler.process(&input, f64::from(per_mille) / 1000.0, &mut output);
            duration += frames as u64 * u64::from(divisor) * 48_000 * u64::from(per_mille);
            assert_eq!(output.len() as u64, duration.div_ceil(denominator));
        }
    }

    #[test]
    fn alternating_ai_rates_preserve_the_total_duration() {
        for clock in [48_681_818, 49_656_530] {
            check_duration(clock, 128, [(1104, 1000), (2208, 1000)]);
        }
    }

    #[test]
    fn steering_alone_can_change_the_step() {
        check_duration(48_681_818, 24, [(1120, 995), (1120, 1005)]);
        check_duration(49_656_530, 31, [(1118, 995), (1118, 1005)]);
    }

    #[test]
    fn skipped_batches_do_not_move_the_next_output() {
        let mut resampler = Resampler::new(48_000);
        let mut output = Vec::new();
        resampler.process(&batch(36_000, vec![[100, -100]; 4]), 1.0, &mut output);
        let mut uninterrupted = resampler.clone();
        let mut expected = output.clone();
        resampler.process(&batch(8_000, vec![]), 1.005, &mut output);
        let mut gap = batch(22_050, vec![[0, 0]; 4]);
        for ratio in [
            0.0,
            -1.0,
            f64::NAN,
            f64::INFINITY,
            f64::from_bits(1),
            f64::MAX,
        ] {
            resampler.process(&gap, ratio, &mut output);
        }
        gap.clocks_per_sample = 0;
        resampler.process(&gap, 1.0, &mut output);
        let next = batch(18_000, vec![[200, -200]; 7]);
        uninterrupted.process(&next, 1.0, &mut expected);
        resampler.process(&next, 1.0, &mut output);
        assert_eq!(output, expected);
    }

    #[test]
    fn reset_starts_from_silence() {
        for rate in [48_000, 36_000] {
            let mut resampler = Resampler::new(48_000);
            let mut output = Vec::new();
            resampler.process(&batch(rate, vec![[7, 7]; 10]), 1.0, &mut output);
            resampler.reset();
            output.clear();
            resampler.process(&batch(48_000, vec![[9, 9]; 4]), 1.0, &mut output);
            assert_eq!(output, [[0, 0], [0, 0], [9, 9], [9, 9]]);
        }
    }

    #[test]
    fn steering_is_bounded_and_centred_on_the_target() {
        let steering = QueueSteering {
            target_frames: 2_000,
            max_deviation: QueueSteering::DEFAULT_MAX_DEVIATION,
        };
        assert_eq!(steering.ratio(2_000), 1.0);
        assert_eq!(steering.ratio(0), 1.005);
        assert_eq!(steering.ratio(4_000), 0.995);
        assert_eq!(steering.ratio(100_000), 0.995);
        assert!(steering.ratio(1_000) > 1.0 && steering.ratio(3_000) < 1.0);
    }

    #[test]
    fn a_zero_rate_batch_is_skipped() {
        let mut output = Vec::new();
        let mut resampler = Resampler::new(48_000);
        resampler.process(&batch(0, vec![[1, 1]; 4]), 1.0, &mut output);
        assert!(output.is_empty());
    }
}
