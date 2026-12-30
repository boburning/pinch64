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
//! [`Splicer`] makes one such join in 1x play, where the sound would run out
//! because the host fell behind, or pile up because it catches up.
//!
//! Both act only on the host's copy of output-rate PCM, never on guest PCM
//! or guest time.

use std::collections::VecDeque;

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
        self.input.extend(input.iter().copied().map(real));
        // Each sequence emits `hop` frames: the crossfaded overlap, then its
        // body. Its own trailing overlap waits for the next sequence.
        let hop = self.sequence - self.overlap;
        while self.position as usize + self.seek + self.sequence <= self.input.len() {
            let start = self.position as usize + self.best_offset(self.position as usize);
            let segment = &self.input[start..start + self.sequence];
            if self.tail.is_empty() {
                output.extend(segment[..self.overlap].iter().map(|&frame| pcm(frame)));
            } else {
                crossfade(&self.tail, segment, output);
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
    /// the last sequence. Zero before the first sequence.
    fn best_offset(&self, position: usize) -> usize {
        if self.tail.is_empty() {
            return 0;
        }
        best_match(&self.tail, &self.input[position..], self.seek)
    }
}

/// How far a pair of sounds may be apart that [`Splicer`] joins, in
/// milliseconds: a period of 50 to 200 Hz, or several of a higher tone.
const SPLICE_MS: std::ops::RangeInclusive<u32> = 5..=20;

/// Makes stereo output-rate PCM longer or shorter by one join, at the same
/// pitch and without holding any of it back.
#[derive(Clone, Debug)]
pub struct Splicer {
    shortest: usize,
    longest: usize,
    overlap: usize,
    /// The end of what played before the next piece.
    before: Vec<[i16; 2]>,
}

impl Splicer {
    /// A splicer for PCM at `rate` frames per second, at least 1 kHz.
    pub fn new(rate: u32) -> Self {
        assert!(rate >= 1_000, "a splicer needs at least 1 kHz");
        let frames = |ms: u32| (u64::from(rate) * u64::from(ms) / 1000) as usize;
        Self {
            shortest: frames(*SPLICE_MS.start()),
            longest: frames(*SPLICE_MS.end()),
            overlap: frames(OVERLAP_MS),
            before: Vec::new(),
        }
    }

    /// Forget earlier sound so that a new interval cannot repeat it.
    pub fn reset(&mut self) {
        self.before.clear();
    }

    /// Remember `piece`, as it plays, for [`Self::lengthen`].
    pub fn played(&mut self, piece: &[[i16; 2]]) {
        let new = &piece[piece.len().saturating_sub(self.longest)..];
        let old = (self.before.len() + new.len()).saturating_sub(self.longest);
        self.before.drain(..old);
        self.before.extend_from_slice(new);
    }

    /// Play 5 to 20 ms before the end of `piece` again, some of which can have
    /// played before it. The piece still ends as it did. Returns the frames
    /// that it grew by, or 0 if there is too little sound to repeat.
    pub fn lengthen(&self, piece: &mut Vec<[i16; 2]>) -> usize {
        let Some(join) = piece.len().checked_sub(self.overlap) else {
            return 0;
        };
        let join_in_all = self.before.len() + join;
        let first = join_in_all.saturating_sub(self.longest);
        let Some(seek) = (join_in_all - first).checked_sub(self.shortest) else {
            return 0;
        };
        let played = self.before.iter().chain(&*piece);
        let all: Vec<_> = played.copied().map(real).collect();
        let end = &all[join_in_all..];
        let again = first + best_match(end, &all[first..], seek + 1);
        piece.truncate(join);
        crossfade(end, &all[again..], piece);
        piece.extend(all[again + self.overlap..].iter().copied().map(pcm));
        join_in_all - again
    }

    /// Leave out at most `count` frames at the start of `queue`, and up to
    /// 20 ms less, so that it goes on from its first frame as well as it can.
    /// Returns how many, or 0 if the count is less than 20 ms or the queue too
    /// short.
    pub fn leave_out(&self, queue: &mut VecDeque<[i16; 2]>, count: usize) -> usize {
        let needed = count + self.overlap + LANES;
        let Some(least) = count.checked_sub(self.longest) else {
            return 0;
        };
        if queue.len() < needed {
            return 0;
        }
        let start: Vec<_> = queue.range(..needed).copied().map(real).collect();
        let old = &start[..self.overlap];
        let least = least.max(self.shortest);
        let left_out = least + best_match(old, &start[least..], count - least + 1);
        let mut join = Vec::with_capacity(self.overlap);
        crossfade(old, &start[left_out..], &mut join);
        queue.drain(..left_out);
        for (frame, joined) in queue.iter_mut().zip(join) {
            *frame = joined;
        }
        left_out
    }
}

/// How many offsets [`best_match`] compares at once.
const LANES: usize = 4;

/// The offset in `0..seek` where `input` is most like `sound`, by normalized
/// cross-correlation over both channels, so antiphase stereo still aligns.
/// The input goes on for at least the length of `sound` and three more frames
/// after the last offset.
fn best_match(sound: &[[f32; 2]], input: &[[f32; 2]], seek: usize) -> usize {
    // Accumulate adjacent offsets together so the compiler can
    // vectorize without changing the order of either sum.
    let mut best = (0, f32::NEG_INFINITY);
    for offset in (0..seek).step_by(LANES) {
        let mut dot = [0.0; LANES];
        let mut energy = [0.0; LANES];
        let windows = input[offset..].array_windows::<LANES>();
        for (&[left, right], window) in sound.iter().zip(windows) {
            for lane in 0..LANES {
                let [l, r] = window[lane];
                dot[lane] = dot[lane] + l * left + r * right;
                energy[lane] = energy[lane] + l * l + r * r;
            }
        }
        for lane in 0..LANES.min(seek - offset) {
            let score = dot[lane] / energy[lane].max(1.0).sqrt();
            if score > best.1 {
                best = (offset + lane, score);
            }
        }
    }
    best.0
}

/// Go from `old` to as much of `new`, evenly.
fn crossfade(old: &[[f32; 2]], new: &[[f32; 2]], output: &mut Vec<[i16; 2]>) {
    let fade = old.len() as f32;
    output.extend(old.iter().zip(new).enumerate().map(|(i, (old, new))| {
        let w = (i as f32 + 0.5) / fade;
        pcm([
            old[0] * (1.0 - w) + new[0] * w,
            old[1] * (1.0 - w) + new[1] * w,
        ])
    }));
}

fn real([left, right]: [i16; 2]) -> [f32; 2] {
    [f32::from(left), f32::from(right)]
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

    /// The largest step between two frames, on the left.
    fn steepest(sound: &[[i16; 2]]) -> i32 {
        sound
            .windows(2)
            .map(|pair| (i32::from(pair[1][0]) - i32::from(pair[0][0])).abs())
            .max()
            .unwrap()
    }

    #[test]
    fn a_splice_joins_in_phase_and_keeps_the_ends() {
        let splicer = Splicer::new(RATE);
        for hertz in [60.0, 97.0, 440.0, 3_000.0] {
            let sound = sine(hertz, 9_600);
            let allowed = steepest(&sound) * 21 / 20 + 2;
            for length in [384, 800, 1_600] {
                let mut splicer = splicer.clone();
                let (before, piece) = sound[..4_000 + length].split_at(4_000);
                // More than a piece, in parts, is more than it remembers.
                before.chunks(700).for_each(|part| splicer.played(part));
                let mut longer = piece.to_vec();
                let added = splicer.lengthen(&mut longer);
                assert!((240..=960).contains(&added), "{hertz} Hz: {added}");
                assert_eq!(longer.len(), length + added);
                assert_eq!(longer.last(), piece.last());
                let whole = [before, &longer].concat();
                assert!(steepest(&whole) <= allowed, "{hertz} Hz, {length} longer");
            }
            for count in [960, 1_700, 5_000] {
                let mut queue: VecDeque<_> = sound.iter().copied().collect();
                let left_out = splicer.leave_out(&mut queue, count);
                assert!(
                    (count - 960..=count).contains(&left_out) && left_out >= 240,
                    "{left_out}"
                );
                assert_eq!(queue.len() + left_out, sound.len());
                let queue = Vec::from(queue);
                assert_eq!(queue[384..], sound[left_out + 384..]);
                assert!((i32::from(queue[0][0]) - i32::from(sound[0][0])).abs() < 40);
                assert!(steepest(&queue) <= allowed, "{hertz} Hz, {count} left out");
            }
        }
    }

    #[test]
    fn a_splice_needs_enough_sound() {
        let mut splicer = Splicer::new(RATE);
        let mut short = sine(440.0, 383);
        assert_eq!(splicer.lengthen(&mut short), 0);
        // With nothing before it, a piece repeats only itself.
        for (length, grows) in [(623, false), (624, true), (800, true)] {
            let mut piece = sine(440.0, length);
            assert_eq!(splicer.lengthen(&mut piece) != 0, grows, "{length}");
        }
        splicer.played(&sine(440.0, 5_000));
        assert_eq!(splicer.before.len(), 960);
        for (length, count, shrinks) in
            [(5_000, 959, false), (1_347, 960, false), (1_348, 960, true)]
        {
            let mut queue = VecDeque::from(sine(440.0, length));
            let left_out = splicer.leave_out(&mut queue, count);
            assert_eq!(left_out != 0, shrinks, "{count} of {length}");
        }
    }
}
