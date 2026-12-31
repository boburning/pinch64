// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use pinch64_host::{Utterance, voice_word_name};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceAction {
    Next,
    Say,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceResult {
    Selected,
    Heard,
    NotListening,
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceFeedback {
    pub sequence: u64,
    pub number: Option<usize>,
    pub count: usize,
    pub name: Option<String>,
    pub result: VoiceResult,
}

impl Player {
    /// Sample presses at the next field boundary without interrupting play.
    pub fn voice_action(&self, action: VoiceAction) -> bool {
        let mut output = self.exchange.observation();
        if output.phase != Phase::Playing
            || output.pending != Pending::None
            || output.movie == MovieStatus::Watching
            || output.rewind.is_some()
            || !output.installed_paks.contains(&PakChoice::Voice)
        {
            return false;
        }
        output.voice.press(action)
    }
}

#[derive(Default)]
pub(super) struct Picker {
    pending: std::collections::VecDeque<VoiceAction>,
    // Never silently substitute another word for a selected dictionary slot.
    picked: Option<(usize, Box<[u8]>)>,
    pub(super) feedback: Option<VoiceFeedback>,
}

impl Picker {
    pub(super) fn press(&mut self, action: VoiceAction) -> bool {
        if self.pending.len() >= 32 {
            return false;
        }
        self.pending.push_back(action);
        true
    }

    pub(super) fn cancel(&mut self) {
        self.pending.clear();
    }

    pub(super) fn apply(&mut self, session: &mut CartridgeSession) -> Option<Utterance> {
        while let Some(action) = self.pending.pop_front() {
            let words = session.machine().voice_words().unwrap_or_default();
            let count = words.len();
            let changed = self
                .picked
                .as_ref()
                .is_some_and(|(i, bytes)| words.get(*i) != Some(bytes));
            if changed {
                self.picked = None;
            }
            if action == VoiceAction::Next {
                let index = self.picked.as_ref().map_or(0, |(i, _)| i + 1);
                self.picked = words.get(index).map(|word| (index, word.clone()));
            }
            let mut feedback = VoiceFeedback {
                sequence: self
                    .feedback
                    .as_ref()
                    .map_or(1, |last| last.sequence.wrapping_add(1)),
                number: self.picked.as_ref().map(|(i, _)| i + 1),
                count,
                name: self
                    .picked
                    .as_ref()
                    .and_then(|(_, word)| voice_word_name(word)),
                result: VoiceResult::Selected,
            };
            if action == VoiceAction::Say {
                let word = self
                    .picked
                    .as_ref()
                    .map_or(Utterance::Unmatched, |(i, _)| Utterance::Word(*i as u16));
                feedback.result = if changed {
                    VoiceResult::Changed
                } else if session.say(word) {
                    VoiceResult::Heard
                } else {
                    VoiceResult::NotListening
                };
                let heard = feedback.result == VoiceResult::Heard;
                self.feedback = Some(feedback);
                return heard.then_some(word);
            }
            self.feedback = Some(feedback);
        }
        None
    }
}
