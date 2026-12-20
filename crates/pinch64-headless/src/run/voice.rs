// SPDX-License-Identifier: GPL-3.0-or-later

//! A virtual Voice Recognition Unit and scripted utterances.

use pinch64_host::{CartridgeSession, Utterance, VoiceOutcomes};

#[derive(clap::Args, Default)]
pub struct VoiceOptions {
    /// Plug a Voice Recognition Unit into controller port 2, 3 or 4 at
    /// boot. That port then takes no controller. Games that use the unit
    /// expect port 4. Movies and traces do not record the unit yet.
    #[arg(long, value_name = "PORT", value_parser = clap::value_parser!(u8).range(2..=4), conflicts_with_all = ["movie", "movie_out", "verify_trace"])]
    voice_unit: Option<u8>,
    /// Before request N, or the first later request at which the unit is
    /// listening and its dictionary holds the word, say dictionary word
    /// WORD (counted from 0 in the order the game loaded them) or `none`
    /// for speech that matches no word. Repeatable, in request order. The
    /// next waits until the game has read this one. An utterance not read
    /// by the end, or one the game discarded by starting or stopping
    /// recognition first, fails the run.
    #[arg(long, value_name = "N=WORD|none", value_parser = planned_say, requires = "voice_unit")]
    say: Vec<PlannedSay>,
}

#[derive(Clone)]
pub struct PlannedSay {
    before: u32,
    utterance: Utterance,
}

fn planned_say(text: &str) -> Result<PlannedSay, String> {
    let (before, word) = text.split_once('=').ok_or("expected N=WORD|none")?;
    let before = before
        .parse()
        .map_err(|_| "expected a request number N from 0")?;
    let utterance = match word {
        "none" => Utterance::Unmatched,
        word => Utterance::Word(
            word.parse()
                .map_err(|_| "expected a word index from 0 or `none`")?,
        ),
    };
    Ok(PlannedSay { before, utterance })
}

/// One utterance, for the report.
#[derive(serde::Serialize)]
pub struct SaidReport {
    pub planned: u32,
    /// The request it was said before.
    pub request: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub word: Option<u16>,
    /// `said` until the game reads it (`answered`) or discards it
    /// (`discarded`).
    pub outcome: &'static str,
}

/// The unit's progress through a run.
pub struct VoiceRun {
    /// The unit's port, counted from 0.
    pub port: usize,
    planned: Vec<PlannedSay>,
    said: Vec<SaidReport>,
    /// The unit's outcome counts when the latest utterance was said.
    counted: VoiceOutcomes,
}

impl VoiceOptions {
    /// Plug in the unit and plan the utterances.
    pub fn start(&self, session: &mut CartridgeSession) -> Result<Option<VoiceRun>, String> {
        let Some(port) = self.voice_unit else {
            return Ok(None);
        };
        let port = usize::from(port - 1);
        if !session.attach_voice_unit(port) {
            return Err(format!(
                "--voice-unit {}: the port has a controller or a Pak",
                port + 1
            ));
        }
        if self
            .say
            .windows(2)
            .any(|pair| pair[1].before < pair[0].before)
        {
            return Err("--say options must be in request order".into());
        }
        Ok(Some(VoiceRun {
            port,
            planned: self.say.clone(),
            said: Vec::new(),
            counted: VoiceOutcomes::default(),
        }))
    }

    pub fn last_say(&self) -> Option<u32> {
        self.say.last().map(|say| say.before)
    }
}

impl VoiceRun {
    /// Settle the latest utterance, then say the next planned one before
    /// request `index` when it is due, the previous one has been read, and
    /// the unit is listening with the word in its dictionary.
    pub fn apply(&mut self, session: &mut CartridgeSession, index: u32) {
        // Wait for the game to read the latest utterance. After a discarded
        // one the run has failed, so say no more.
        if !self.settle(session) {
            return;
        }
        let machine = session.machine();
        let outcomes = machine.voice_outcomes().unwrap_or_default();
        let Some(planned) = self
            .planned
            .get(self.said.len())
            .filter(|p| p.before <= index)
        else {
            return;
        };
        let words = machine.voice_words().map_or(0, <[_]>::len);
        let word = match planned.utterance {
            Utterance::Word(word) if usize::from(word) >= words => return,
            Utterance::Word(word) => Some(word),
            Utterance::Unmatched => None,
        };
        if !machine.voice_listening() {
            return;
        }
        // A halted session refuses; the utterance then stays unsaid.
        if !session.say(planned.utterance) {
            return;
        }
        self.counted = outcomes;
        self.said.push(SaidReport {
            planned: planned.before,
            request: index,
            word,
            outcome: "said",
        });
    }

    /// Whether the latest utterance, if any, has been answered, after
    /// recording what became of it.
    fn settle(&mut self, session: &CartridgeSession) -> bool {
        let outcomes = session.machine().voice_outcomes().unwrap_or_default();
        let Some(last) = self.said.last_mut() else {
            return true;
        };
        if last.outcome == "said" {
            if outcomes.discarded > self.counted.discarded {
                last.outcome = "discarded";
            } else if outcomes.delivered > self.counted.delivered {
                last.outcome = "answered";
            }
        }
        last.outcome == "answered"
    }

    /// Settle the latest utterance at the end of the run, and list the
    /// problems that fail it.
    pub fn finish(&mut self, session: &CartridgeSession) -> Vec<String> {
        self.settle(session);
        let mut problems: Vec<String> = self
            .said
            .iter()
            .filter(|said| said.outcome != "answered")
            .map(|said| {
                let what = if said.outcome == "discarded" {
                    "the game discarded it before reading it"
                } else {
                    "the game had not read it by the end of the run"
                };
                format!("--say {}: {what}", said.planned)
            })
            .collect();
        problems.extend(self.planned[self.said.len()..].iter().map(|planned| {
            format!(
                "--say {}: not said by the end of the run: the unit was not listening for that word, or an earlier utterance was unread or discarded",
                planned.before
            )
        }));
        problems
    }
    /// The report: the port, the dictionary as the guest loaded it, as hex
    /// bytes, and each utterance.
    pub fn report(&self, session: &CartridgeSession) -> serde_json::Value {
        let words: Vec<String> = session
            .machine()
            .voice_words()
            .unwrap_or_default()
            .iter()
            .map(|word| word.iter().map(|byte| format!("{byte:02x}")).collect())
            .collect();
        serde_json::json!({
            "port": self.port + 1,
            "dictionary": words,
            "listening": session.machine().voice_listening(),
            "said": self.said,
        })
    }
}
