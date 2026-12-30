// SPDX-License-Identifier: GPL-3.0-or-later

//! Keep feedback in request order. The kernel can reuse an effect ID
//! immediately after erasure, even on the same pad.

use rustix::time::{ClockId, clock_gettime};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub const FF_RUMBLE: u16 = 0x50;
pub type Log = Vec<(f64, Value)>;

#[derive(Default)]
pub struct Feedback {
    effects: HashMap<i32, [u16; 2]>,
    // Retain the strength at play separately from subsequent uploads.
    playing: HashMap<i32, [u16; 2]>,
    pub log: Log,
}

impl Feedback {
    fn record(&mut self, entry: Value) {
        let t = clock_gettime(ClockId::Monotonic);
        self.log
            .push((t.tv_sec as f64 + t.tv_nsec as f64 * 1e-9, entry));
    }

    pub fn upload(&mut self, effect: &libc::ff_effect) -> bool {
        // Linux input.h puts ff_rumble_effect first in the union.
        // libc exposes the union as an array of native words.
        let bytes = effect.u[0].to_ne_bytes();
        let strong = u16::from_ne_bytes([bytes[0], bytes[1]]);
        let weak = u16::from_ne_bytes([bytes[2], bytes[3]]);
        let accepted = effect.type_ == FF_RUMBLE && effect.id >= 0;
        if accepted {
            self.effects.insert(effect.id.into(), [strong, weak]);
        }
        self.record(
            json!({"kind":"upload", "effect":effect.id, "type":effect.type_,
            "strong":strong,"weak":weak,"length":effect.replay.length,
            "delay":effect.replay.delay, "accepted":accepted}),
        );
        accepted
    }

    pub fn erase(&mut self, effect: i32) {
        self.effects.remove(&effect);
        self.playing.remove(&effect);
        self.record(json!({"kind":"erase","effect":effect}));
    }

    pub fn play(&mut self, effect: i32, count: i32) {
        let [strong, weak] = self.effects.get(&effect).copied().unwrap_or_default();
        let kind = if count <= 0 {
            self.playing.remove(&effect);
            "stop"
        } else {
            self.playing.insert(effect, [strong, weak]);
            "play"
        };
        self.record(json!({"kind":kind,"effect":effect,"count":count,"strong":strong,"weak":weak}));
    }

    pub fn vibrating(&self) -> bool {
        self.playing
            .keys()
            .any(|id| self.effects.get(id).is_some_and(|v| *v != [0, 0]))
    }

    pub fn playing_at_full_strength(&self) -> bool {
        self.playing
            .iter()
            .any(|(id, power)| *power == [u16::MAX; 2] && self.effects.get(id) == Some(power))
    }
}

pub fn nonzero_play(entry: &Value) -> bool {
    entry["kind"] == "play"
        && entry["count"].as_i64().is_some_and(|n| n > 0)
        && (entry["strong"] != 0 || entry["weak"] != 0)
}

#[derive(Default)]
pub struct Playback {
    pub full_upload: bool,
    pub full_play: bool,
    pub stopped_through_sdl: bool,
}

/// Follow each accepted upload until replaced or erased. A kernel stop
/// on close cannot substitute for SDL's accepted zero after the last play.
pub fn playback(log: &[(f64, Value)]) -> Playback {
    let mut evidence = Playback::default();
    let mut full = HashSet::new();
    let mut played = false;
    let mut pending = HashSet::new();
    let mut erased_while_pending = false;
    for (_, event) in log {
        let id = event["effect"].as_i64().expect("recorded effect ID");
        let maximum = event["strong"] == u16::MAX && event["weak"] == u16::MAX;
        if nonzero_play(event) {
            played = true;
            pending.insert(id);
            evidence.full_play |= maximum && full.contains(&id);
        } else if event["kind"] == "erase" {
            full.remove(&id);
            erased_while_pending |= pending.contains(&id);
        } else if event["kind"] == "upload"
            && event["accepted"] == true
            && event["type"] == FF_RUMBLE
            && id >= 0
        {
            if maximum {
                evidence.full_upload = true;
                full.insert(id);
            } else {
                full.remove(&id);
                if event["strong"] == 0 && event["weak"] == 0 {
                    pending.remove(&id);
                }
            }
        }
    }
    evidence.stopped_through_sdl = played && !erased_while_pending && pending.is_empty();
    evidence
}

pub fn summarize(mut log: &[(f64, Value)]) -> Value {
    let mut out = Vec::new();
    let rounded = |time: f64| (time * 1000.).round_ties_even() / 1000.;
    while let Some((when, event)) = log.first() {
        let n = log.iter().take_while(|(_, entry)| entry == event).count();
        let mut entry = event.clone();
        entry["repeats"] = json!(n);
        entry["first"] = json!(rounded(*when));
        entry["last"] = json!(rounded(log[n - 1].0));
        out.push(entry);
        log = &log[n..];
    }
    Value::Array(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upload(feedback: &mut Feedback, id: i16, power: [u16; 2], valid: bool) {
        // SAFETY: ff_effect consists solely of integer fields.
        let mut effect: libc::ff_effect = unsafe { std::mem::zeroed() };
        effect.type_ = if valid { 0x50 } else { 0x51 };
        effect.id = id;
        effect.replay.length = 250;
        let mut bytes = effect.u[0].to_ne_bytes();
        bytes[..2].copy_from_slice(&power[0].to_ne_bytes());
        bytes[2..4].copy_from_slice(&power[1].to_ne_bytes());
        effect.u[0] = usize::from_ne_bytes(bytes) as _;
        assert_eq!(feedback.upload(&effect), valid);
    }

    #[test]
    fn require_an_accepted_zero_for_each_active_effect_before_reuse() {
        let mut pad = Feedback::default();
        upload(&mut pad, 2, [65535, 65535], true);
        upload(&mut pad, 7, [123, 456], true);
        assert!(!pad.vibrating());
        pad.play(2, 1);
        pad.play(7, 2);
        assert!(pad.playing_at_full_strength());
        assert_eq!(
            pad.log[3].1,
            json!({"kind":"play","effect":7,"count":2,"strong":123,"weak":456})
        );
        upload(&mut pad, 2, [0, 0], true);
        upload(&mut pad, 7, [0, 0], false);
        assert!(pad.vibrating());
        assert!(!pad.playing_at_full_strength());
        upload(&mut pad, 7, [65535, 65535], true);
        assert!(
            !pad.playing_at_full_strength(),
            "weak play before full upload"
        );
        pad.play(7, 0);
        assert!(!pad.vibrating());
        assert!(!playback(&pad.log).stopped_through_sdl);
        let mut kernel_only = pad.log.clone();
        let next = kernel_only.len();
        kernel_only.push((10., json!({"kind":"erase","effect":7})));
        upload(&mut pad, 7, [0, 0], true);
        pad.erase(7);
        kernel_only.extend_from_slice(&pad.log[next..]);
        assert!(!playback(&kernel_only).stopped_through_sdl);
        assert!(playback(&pad.log).stopped_through_sdl);
        assert!(!playback(&[]).stopped_through_sdl);
    }

    #[test]
    fn only_adjacent_identical_requests_collapse() {
        let a = json!({"kind":"play","effect":1,"count":1});
        let b = json!({"kind":"play","effect":1,"count":2});
        let out = summarize(&[
            (2.0011, a.clone()),
            (2.0028, a.clone()),
            (2.01, b),
            (2.02, a),
        ]);
        assert_eq!(
            out[0],
            json!({"kind":"play","effect":1,"count":1,"first":2.001,"last":2.003,"repeats":2})
        );
        assert_eq!(out[1]["repeats"], 1);
        assert_eq!(out[2]["repeats"], 1);
    }
}
