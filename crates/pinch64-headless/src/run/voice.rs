// SPDX-License-Identifier: GPL-3.0-or-later

//! A virtual Voice Recognition Unit and scripted utterances.

use pinch64_host::{CartridgeSession, Utterance};

#[derive(clap::Args, Default)]
pub struct VoiceOptions {
    /// Plug a Voice Recognition Unit into controller port 2, 3 or 4 at
    /// boot. That port then takes no controller. Games that use the unit
    /// expect port 4. Movies and traces do not record the unit yet.
    #[arg(long, value_name = "PORT", value_parser = clap::value_parser!(u8).range(2..=4), conflicts_with_all = ["movie", "movie_out", "verify_trace"])]
    voice_unit: Option<u8>,
    /// Before request N, or the first later request at which the unit is
    /// listening, say dictionary word WORD (counted from 0 in the order the
    /// game loaded them) or `none` for speech that matches no word.
    /// Repeatable, in request order. A word the dictionary lacks when it is
    /// said, or a said word still waiting at the end, fails the run.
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
                .map_err(|_| "expected a word index from 0 to 65534 or `none`")?,
        ),
    };
    if utterance == Utterance::Word(u16::MAX) {
        return Err("expected a word index from 0 to 65534 or `none`".into());
    }
    Ok(PlannedSay { before, utterance })
}

/// One utterance, for the report.
#[derive(serde::Serialize)]
pub struct SaidReport {
    pub planned: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub word: Option<u16>,
    pub outcome: &'static str,
}

/// The unit's progress through a run.
pub struct VoiceRun {
    /// The unit's port, counted from 0.
    pub port: usize,
    planned: Vec<PlannedSay>,
    next: usize,
    said: Vec<SaidReport>,
    failed: bool,
}

impl VoiceOptions {
    /// The planned utterances, in request order.
    pub fn start(&self, session: &mut CartridgeSession) -> Result<Option<VoiceRun>, String> {
        let Some(port) = self.voice_unit else {
            return Ok(None);
        };
        let port = usize::from(port - 1);
        if !session.attach_voice_unit(port) {
            return Err(format!(
                "--voice-unit {}: the port is in use or the session has no cartridge controller ports",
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
            next: 0,
            said: Vec::new(),
            failed: false,
        }))
    }

    pub fn last_say(&self) -> Option<u32> {
        self.say.last().map(|say| say.before)
    }
}

impl VoiceRun {
    /// Say the next planned utterance before request `index` when it is due
    /// and the unit is listening. One utterance per request at most.
    pub fn apply(&mut self, session: &mut CartridgeSession, index: u32) {
        let Some(planned) = self.planned.get(self.next).filter(|p| p.before <= index) else {
            return;
        };
        if self.failed || !session.machine().voice_listening() {
            return;
        }
        let said = session.say(planned.utterance);
        let word = match planned.utterance {
            Utterance::Word(word) => Some(word),
            Utterance::Unmatched => None,
        };
        self.said.push(SaidReport {
            planned: planned.before,
            request: said.then_some(index),
            word,
            outcome: if said { "said" } else { "unknown_word" },
        });
        self.failed |= !said;
        self.next += 1;
    }

    /// Problems that fail the run: a refused or unsaid utterance.
    pub fn problems(&self) -> Vec<String> {
        let mut problems: Vec<String> = self
            .said
            .iter()
            .filter(|said| said.request.is_none())
            .map(|said| {
                format!(
                    "--say {}: the dictionary had no word {}",
                    said.planned,
                    said.word.unwrap_or_default()
                )
            })
            .collect();
        if !self.failed {
            problems.extend(self.planned[self.next..].iter().map(|planned| {
                format!(
                    "--say {}: the unit was not listening by the end of the run",
                    planned.before
                )
            }));
        }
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
