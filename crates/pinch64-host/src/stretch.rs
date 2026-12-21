// SPDX-License-Identifier: GPL-3.0-or-later

//! Pitch-preserving time compression for fast-forward sound.
//!
//! Fast-forward produces guest audio faster than a device plays it.
//! Playing all of it raises its pitch, and dropping the excess plays it in
//! pieces. [`TimeStretch`] instead shortens the output and keeps the pitch,
//! as DuckStation and PCSX2 do with SoundTouch. It is a small synchronized
//! overlap-add (SOLA) stretcher of the kind SoundTouch's `TDStretch` uses:
//! it copies short sequences of the input, skips input between them by the
//! tempo, and joins each sequence where its start best matches the end of
//! the previous one by cross-correlation, with a short crossfade.
//!
//! It acts only on the host's copy of output-rate PCM, never on guest PCM
//! or guest time.

/// Sequence, seek window and overlap lengths, in milliseconds, as
/// SoundTouch chooses them at tempo 2 and above.
const SEQUENCE_MS: u32 = 40;
const SEEK_MS: u32 = 15;
const OVERLAP_MS: u32 = 8;

/// The tempo range [`TimeStretch::process`] accepts.
const TEMPOS: std::ops::RangeInclusive<f64> = 0.5..=8.0;

/// Compresses stereo output-rate PCM in time without changing its pitch.
#[derive(Clone, Debug)]
pub struct TimeStretch {
    /// Frames in one sequence, including its trailing overlap.
    sequence: usize,
    /// Frames past the nominal position where a sequence may start.
    seek: usize,
    overlap: usize,
    /// Input not yet consumed. `position` indexes into it.
    input: Vec<[f32; 2]>,
    /// The nominal start of the next sequence, in input frames.
    position: f64,
    /// The overlap that continued the last sequence, to crossfade into the
    /// next. Empty before the first sequence.
    tail: Vec<[f32; 2]>,
}

impl TimeStretch {
    /// A stretcher for PCM at `rate` frames per second, at least 1 kHz.
    pub fn new(rate: u32) -> Self {
        assert!(rate >= 1_000, "a stretcher needs at least 1 kHz");
        let frames = |ms: u32| (u64::from(rate) * u64::from(ms) / 1000).max(1) as usize;
        Self {
            sequence: frames(SEQUENCE_MS),
            seek: frames(SEEK_MS),
            overlap: frames(OVERLAP_MS),
            input: Vec::new(),
            position: 0.0,
            tail: Vec::new(),
        }
    }

    /// Forget buffered input: the next call starts a new timeline.
    pub fn reset(&mut self) {
        self.input.clear();
        self.position = 0.0;
        self.tail.clear();
    }

    /// The most input, in frames, a call can keep for the next one.
    pub fn latency(&self) -> usize {
        self.seek + self.sequence
    }

    /// Append `input`, played `tempo` times faster at the same pitch, onto
    /// `output`. Each call keeps the input it can't use yet, at most
    /// [`latency`](Self::latency) frames, for the next call. The tempo is
    /// clamped to 0.5 to 8; one that isn't finite is treated as 1.
    pub fn process(&mut self, input: &[[i16; 2]], tempo: f64, output: &mut Vec<[i16; 2]>) {
        let tempo = if tempo.is_finite() {
            tempo.clamp(*TEMPOS.start(), *TEMPOS.end())
        } else {
            1.0
        };
        self.input
            .extend(input.iter().map(|&[l, r]| [f32::from(l), f32::from(r)]));
        // Each sequence emits `hop` frames: the crossfaded overlap, then its
        // body. Its own trailing overlap waits for the next sequence.
        let hop = self.sequence - self.overlap;
        while self.position as usize + self.seek + self.sequence <= self.input.len() {
            let start = self.position as usize + self.best_offset(self.position as usize);
            let segment = &self.input[start..start + self.sequence];
            if self.tail.is_empty() {
                output.extend(segment[..self.overlap].iter().map(|&frame| pcm(frame)));
            } else {
                let fade = self.overlap as f32;
                output.extend(self.tail.iter().zip(segment).enumerate().map(
                    |(i, (&old, &new))| {
                        let w = (i as f32 + 0.5) / fade;
                        pcm([
                            old[0] * (1.0 - w) + new[0] * w,
                            old[1] * (1.0 - w) + new[1] * w,
                        ])
                    },
                ));
            }
            output.extend(segment[self.overlap..hop].iter().map(|&frame| pcm(frame)));
            self.tail.clear();
            self.tail.extend_from_slice(&segment[hop..]);
            self.position += hop as f64 * tempo;
        }
        let consumed = (self.position as usize).min(self.input.len());
        self.input.drain(..consumed);
        self.position -= consumed as f64;
    }

    /// The offset in `0..seek` from `position` whose start best continues
    /// the last sequence, by normalized cross-correlation over both
    /// channels, so antiphase stereo still aligns. Zero before the first
    /// sequence.
    fn best_offset(&self, position: usize) -> usize {
        if self.tail.is_empty() {
            return 0;
        }
        // Accumulate adjacent offsets together so the compiler can
        // vectorize without changing the order of either sum.
        const LANES: usize = 4;
        let mut best = (0, f32::NEG_INFINITY);
        for offset in (0..self.seek).step_by(LANES) {
            let mut dot = [0.0; LANES];
            let mut energy = [0.0; LANES];
            // A full sequence follows the seek range, so even the last
            // partial group has room for the overlap and three more frames.
            let windows = self.input[position + offset..].array_windows::<LANES>();
            for (&[left, right], window) in self.tail.iter().zip(windows) {
                for lane in 0..LANES {
                    let [l, r] = window[lane];
                    dot[lane] = dot[lane] + l * left + r * right;
                    energy[lane] = energy[lane] + l * l + r * r;
                }
            }
            for lane in 0..LANES.min(self.seek - offset) {
                let score = dot[lane] / energy[lane].max(1.0).sqrt();
                if score > best.1 {
                    best = (offset + lane, score);
                }
            }
        }
        best.0
    }
}

fn pcm([left, right]: [f32; 2]) -> [i16; 2] {
    [left.round() as i16, right.round() as i16]
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    #[test]
    fn join_search_matches_one_offset_at_a_time() {
        // All four remainders of the seek length, plus common device rates.
        for rate in [1_000, 1_100, 1_140, 1_200, 44_100, RATE] {
            let mut stretch = TimeStretch::new(rate);
            let position = 3;
            let mut state = 123u32;
            let mut sample = || {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                f32::from((state >> 16) as i16)
            };
            stretch.input = (0..position + stretch.latency())
                .map(|_| [sample(), sample()])
                .collect();
            // Include an exact match just beyond the last legal offset.
            let seek = stretch.seek;
            for target in [0, seek / 2, seek - 1, seek] {
                let input = &stretch.input[position..];
                stretch.tail = input[target..target + stretch.overlap].to_vec();
                let mut best = (0, f32::NEG_INFINITY);
                for (offset, frame) in input.windows(stretch.overlap).take(seek).enumerate() {
                    let mut dot = 0.0;
                    let mut energy = 0.0f32;
                    for (&new, &old) in frame.as_flattened().iter().zip(stretch.tail.as_flattened())
                    {
                        dot += new * old;
                        energy += new * new;
                    }
                    let score = dot / energy.max(1.0).sqrt();
                    if score > best.1 {
                        best = (offset, score);
                    }
                }
                if target < seek {
                    assert_eq!(best.0, target);
                }
                assert_eq!(stretch.best_offset(position), best.0, "{rate}, {target}");
            }
        }
    }

    #[test]
    fn join_search_keeps_the_first_tie_at_stereo_sample_precision() {
        // Offsets 0 and 8 tie when the left and right products are
        // added in order. Summing each pair first makes offset 8 win.
        let mut stretch = TimeStretch::new(1_000);
        stretch.tail = [
            [2843, -11388],
            [11305, -4154],
            [4568, -1232],
            [-7564, -5150],
            [5966, -6458],
            [-15938, 9421],
            [2034, 3287],
            [8627, 1060],
        ]
        .map(|pair: [i16; 2]| pair.map(f32::from))
        .to_vec();
        stretch.input = stretch.tail.repeat(2);
        stretch.input[8][1] += 1.0;
        stretch.input.resize(stretch.latency(), [0.0; 2]);
        assert_eq!(stretch.best_offset(0), 0);
    }

    fn sine(frequency: f64, frames: usize) -> Vec<[i16; 2]> {
        stereo(frequency, frames, 0.5)
    }

    /// A sine at 10,000 on the left and `right` times it on the right.
    fn stereo(frequency: f64, frames: usize, right: f64) -> Vec<[i16; 2]> {
        (0..frames)
            .map(|n| {
                let value = 10_000.0
                    * (2.0 * std::f64::consts::PI * frequency * n as f64 / f64::from(RATE)).sin();
                [value.round() as i16, (value * right).round() as i16]
            })
            .collect()
    }

    /// The smallest left-channel peak over each whole `period`, away from
    /// the edges. A join out of phase dips the envelope.
    fn lowest_peak(output: &[[i16; 2]], period: usize) -> i16 {
        let middle = &output[output.len() / 8..output.len() * 7 / 8];
        middle
            .chunks_exact(period)
            .map(|cycle| cycle.iter().map(|frame| frame[0].abs()).max().unwrap())
            .min()
            .unwrap()
    }

    fn stretch(input: &[[i16; 2]], tempo: f64, chunk: usize) -> Vec<[i16; 2]> {
        let mut stretcher = TimeStretch::new(RATE);
        let mut output = Vec::new();
        for part in input.chunks(chunk) {
            stretcher.process(part, tempo, &mut output);
        }
        output
    }

    /// Frequency by rising zero crossings of the left channel, away from
    /// the edges.
    fn frequency(output: &[[i16; 2]]) -> f64 {
        let middle = &output[output.len() / 8..output.len() * 7 / 8];
        let rises = middle
            .windows(2)
            .filter(|pair| pair[0][0] < 0 && pair[1][0] >= 0)
            .count();
        rises as f64 * f64::from(RATE) / middle.len() as f64
    }

    #[test]
    fn output_shortens_by_the_tempo() {
        let input = sine(440.0, 2 * RATE as usize);
        let held = (RATE * (SEQUENCE_MS + SEEK_MS) / 1000) as f64;
        // The last sequence emits its whole hop at once.
        let hop = (RATE * (SEQUENCE_MS - OVERLAP_MS) / 1000) as f64;
        for tempo in [1.0, 1.5, 2.0, 3.0, 4.0] {
            let output = stretch(&input, tempo, 800);
            let expected = input.len() as f64 / tempo;
            // At most `held` input frames stay buffered, `held / tempo`
            // frames of output; the last sequence may emit a hop early.
            let missing = expected - output.len() as f64;
            assert!(
                (-hop..=held / tempo).contains(&missing),
                "tempo {tempo}: {} frames for {expected}",
                output.len()
            );
        }
    }

    #[test]
    fn pitch_stays_while_time_shrinks() {
        let input = sine(440.0, 2 * RATE as usize);
        for tempo in [1.0, 2.0, 4.0] {
            let output = stretch(&input, tempo, 1_024);
            let measured = frequency(&output);
            assert!(
                (measured - 440.0).abs() < 440.0 * 0.02,
                "tempo {tempo}: {measured} Hz"
            );
            // Joins land in phase: every period keeps the sine's peak.
            assert!(lowest_peak(&output, 110) >= 9_800, "tempo {tempo}");
            // No step much larger than the sine's own.
            let slope = 2.0 * std::f64::consts::PI * 440.0 / f64::from(RATE) * 10_000.0;
            let largest = output
                .windows(2)
                .map(|pair| (i32::from(pair[1][0]) - i32::from(pair[0][0])).abs())
                .max()
                .unwrap();
            assert!(
                f64::from(largest) < 1.5 * slope,
                "tempo {tempo}: step {largest}"
            );
        }
    }

    #[test]
    fn antiphase_stereo_still_joins_in_phase() {
        let input = stereo(440.0, 2 * RATE as usize, -1.0);
        for tempo in [2.0, 4.0] {
            let output = stretch(&input, tempo, 1_024);
            assert!(lowest_peak(&output, 110) >= 9_800, "tempo {tempo}");
        }
    }

    #[test]
    fn chunking_and_reset_do_not_change_the_result() {
        let input = sine(523.25, RATE as usize);
        let whole = stretch(&input, 2.5, input.len());
        for chunk in [1, 97, 800, 4_096] {
            assert_eq!(stretch(&input, 2.5, chunk), whole, "chunk {chunk}");
        }
        let mut stretcher = TimeStretch::new(RATE);
        let mut output = Vec::new();
        stretcher.process(&sine(200.0, 10_000), 3.0, &mut output);
        stretcher.reset();
        output.clear();
        stretcher.process(&input, 2.5, &mut output);
        assert_eq!(output, whole);
    }

    #[test]
    fn silence_and_odd_tempos_stay_silent_and_bounded() {
        let silence = vec![[0, 0]; RATE as usize];
        assert!(
            stretch(&silence, 2.0, 512)
                .iter()
                .all(|&frame| frame == [0, 0])
        );
        let input = sine(440.0, RATE as usize);
        assert_eq!(stretch(&input, f64::NAN, 800), stretch(&input, 1.0, 800));
        assert_eq!(stretch(&input, -2.0, 800), stretch(&input, 0.5, 800));
        assert_eq!(stretch(&input, 1e300, 800), stretch(&input, 8.0, 800));
    }
}
