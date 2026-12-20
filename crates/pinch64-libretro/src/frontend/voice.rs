// SPDX-License-Identifier: GPL-3.0-or-later

//! The Voice Recognition Unit's word picker. The player picks a word from the
//! dictionary the game loaded with one RetroPad button and says it with
//! another, both buttons the N64 mapping leaves free.

use crate::retro::{VOICE_NEXT, VOICE_SAY};
use pinch64_host::{CartridgeSession, Utterance, VoiceOutcomes};

/// The unit's port, counted from 0, and the word the player has picked.
pub(super) struct VoicePicker {
    pub(super) port: usize,
    /// A dictionary index, or `None` for speech that matches no word, the
    /// choice until the player picks a word.
    choice: Option<usize>,
    /// The RetroPad buttons held in the previous run, to act on presses.
    held: u16,
    /// The unit's outcome counts before the latest word said. While they
    /// are unchanged, the game has not yet read or dropped that word.
    said_at: Option<VoiceOutcomes>,
}

impl VoicePicker {
    pub(super) fn new(port: usize) -> Self {
        Self {
            port,
            choice: None,
            held: 0,
            said_at: None,
        }
    }

    /// Before a run: act on presses of the picker's buttons in controller
    /// 1's RetroPad `buttons`, and return a message for the player.
    pub(super) fn update(
        &mut self,
        session: &mut CartridgeSession,
        buttons: u16,
    ) -> Option<String> {
        let pressed = buttons & !self.held;
        self.held = buttons;
        let words = session.machine().voice_words().map_or(0, <[_]>::len);
        // A reset or a new dictionary can leave fewer words than before.
        self.choice = self.choice.filter(|&choice| choice < words);
        let mut message = None;
        if pressed & (1 << VOICE_NEXT) != 0 {
            self.choice = match self.choice {
                None => (words > 0).then_some(0),
                Some(choice) => Some(choice + 1).filter(|&next| next < words),
            };
            message = Some(if words == 0 {
                "The game has loaded no voice words yet. L3 says speech that matches no word."
                    .to_owned()
            } else {
                format!("{}. L3 says it.", self.label(words))
            });
        }
        if pressed & (1 << VOICE_SAY) != 0 {
            let utterance = self.choice.map_or(Utterance::Unmatched, |choice| {
                Utterance::Word(u16::try_from(choice).expect("the unit holds at most 255 words"))
            });
            let outcomes = session.machine().voice_outcomes();
            message = Some(if session.say(utterance) {
                self.said_at = outcomes;
                format!("Said: {}.", self.label(words).to_lowercase())
            } else if session.halted().is_some() {
                "The game has stopped, so the Voice Recognition Unit cannot hear words.".to_owned()
            } else if self.said_at.is_some() && self.said_at == outcomes {
                "The Voice Recognition Unit is still busy with the last word. Press L3 again once the game has reacted.".to_owned()
            } else {
                "The Voice Recognition Unit is not listening. Hold the game's talk button, then press L3 again.".to_owned()
            });
        }
        message
    }

    fn label(&self, words: usize) -> String {
        if let Some(choice) = self.choice {
            format!("Voice word {} of {words}", choice + 1)
        } else {
            "Speech that matches no word".to_owned()
        }
    }
}
