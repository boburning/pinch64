// SPDX-License-Identifier: GPL-3.0-or-later

//! The Voice Recognition Unit's word picker. The player picks a word from the
//! dictionary the game loaded with one RetroPad button and says it with
//! another, both buttons the N64 mapping leaves free.

use crate::retro::{VOICE_NEXT, VOICE_SAY};
use pinch64_host::{CartridgeSession, Utterance, voice_word_name};

/// The unit's port, counted from 0, and the word the player has picked.
pub(super) struct VoicePicker {
    pub(super) port: usize,
    /// A dictionary index, or `None` for speech that matches no word, the
    /// choice until the player picks a word.
    choice: Option<usize>,
    /// The RetroPad buttons held in the previous run, to act on presses.
    held: u16,
}

impl VoicePicker {
    pub(super) fn new(port: usize) -> Self {
        Self {
            port,
            choice: None,
            held: 0,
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
        let dictionary = session.machine().voice_words().unwrap_or_default();
        let words = dictionary.len();
        // The name of the word picked when the buttons were read, if any.
        let named = |choice: Option<usize>| choice.and_then(|c| voice_word_name(&dictionary[c]));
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
                format!(
                    "{}. L3 says it.",
                    label(self.choice, words, named(self.choice))
                )
            });
        }
        if pressed & (1 << VOICE_SAY) != 0 {
            let picked = label(self.choice, words, named(self.choice));
            let utterance = self.choice.map_or(Utterance::Unmatched, |choice| {
                Utterance::Word(u16::try_from(choice).expect("the unit holds at most 255 words"))
            });
            message = Some(if session.say(utterance) {
                format!("Said: {}.", lowercase_first(&picked))
            } else if session.halted().is_some() {
                "The game has stopped, so the Voice Recognition Unit cannot hear words.".to_owned()
            } else {
                // Not listening, or the game has not read the last word yet.
                "The Voice Recognition Unit is not listening. Hold the game's talk button, then press L3 again.".to_owned()
            });
        }
        message
    }
}

/// What the player has picked: a word by its place in the dictionary and,
/// when it has one, its readable name, or speech that matches no word.
fn label(choice: Option<usize>, words: usize, name: Option<String>) -> String {
    match (choice, name) {
        (Some(choice), Some(name)) => format!("Voice word {} of {words}, {name}", choice + 1),
        (Some(choice), None) => format!("Voice word {} of {words}", choice + 1),
        (None, _) => "Speech that matches no word".to_owned(),
    }
}

fn lowercase_first(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_lowercase().chain(chars).collect())
        .unwrap_or_default()
}
