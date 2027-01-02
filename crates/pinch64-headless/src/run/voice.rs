// SPDX-License-Identifier: GPL-3.0-or-later

//! A virtual Voice Recognition Unit and scripted utterances.

use pinch64_host::movie::{SayEvent, VoiceUnit};
use pinch64_host::{CartridgeSession, Utterance, VoiceOutcomes, voice_word_name};

#[derive(clap::Args, Default)]
pub struct VoiceOptions {
    /// Plug a Voice Recognition Unit into controller port 2, 3 or 4 at
    /// boot. That port then takes no controller. Games that use the unit
    /// expect port 4. `--movie-out` records the unit and each utterance at
    /// the request it was said before, and `--movie` says them again, so
    /// this option does not go with `--movie`. Traces do not record the
    /// unit.
    #[arg(long, value_name = "PORT", value_parser = clap::value_parser!(u8).range(2..=4), conflicts_with_all = ["movie", "verify_trace"])]
    pub(super) voice_unit: Option<u8>,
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
    /// A movie's utterances, each said at exactly its request.
    replay: bool,
    /// The request at which the unit refused a movie's utterance.
    refused: Option<u32>,
}

impl VoiceOptions {
    /// Plug in the unit and plan the utterances.
    pub fn start(
        &self,
        session: &mut CartridgeSession,
        automatic: Option<u8>,
    ) -> Result<Option<VoiceRun>, String> {
        let Some(port) = self.voice_unit.or(automatic) else {
            return Ok(None);
        };
        let port =
            attach(session, port).map_err(|error| format!("--voice-unit {port}: {error}"))?;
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
            replay: false,
            refused: None,
        }))
    }

    pub fn last_say(&self) -> Option<u32> {
        self.say.last().map(|say| say.before)
    }
}

/// Plug the unit into `port`, counted from 1, and return the port counted
/// from 0.
fn attach(session: &mut CartridgeSession, port: u8) -> Result<usize, String> {
    let index = usize::from(port - 1);
    if session.attach_voice_unit(index) {
        Ok(index)
    } else {
        Err("the port has a controller or a Pak".to_owned())
    }
}

impl VoiceRun {
    /// Plug in a movie's unit and say its utterances at their requests.
    pub fn replay(session: &mut CartridgeSession, unit: &VoiceUnit) -> Result<Self, String> {
        let port = attach(session, unit.port)
            .map_err(|error| format!("the movie's `voice-unit {}`: {error}", unit.port))?;
        Ok(Self {
            port,
            planned: unit
                .said
                .iter()
                .map(|said| PlannedSay {
                    before: said.request,
                    utterance: said.utterance,
                })
                .collect(),
            said: Vec::new(),
            counted: VoiceOutcomes::default(),
            replay: true,
            refused: None,
        })
    }

    /// The unit and what was said to it, for a movie.
    pub fn recorded(&self) -> VoiceUnit {
        VoiceUnit {
            port: u8::try_from(self.port + 1).expect("ports 2 to 4"),
            said: self
                .said
                .iter()
                .map(|said| SayEvent {
                    request: said.request,
                    utterance: said.word.map_or(Utterance::Unmatched, Utterance::Word),
                })
                .collect(),
        }
    }

    /// How problems name a planned utterance.
    fn label(&self, planned: &PlannedSay) -> String {
        if self.replay {
            let word = match planned.utterance {
                Utterance::Word(word) => word.to_string(),
                Utterance::Unmatched => "none".to_owned(),
            };
            format!("--movie `say {} {word}`", planned.before)
        } else {
            format!("--say {}", planned.before)
        }
    }

    /// Settle the latest utterance, then say the next planned one before
    /// request `index` when it is due, the previous one has been read, and
    /// the unit is listening with the word in its dictionary.
    pub fn apply(&mut self, session: &mut CartridgeSession, index: u32) {
        // Wait for the game to read the latest utterance. After a discarded
        // one the run has failed, so say no more. A movie's utterance comes
        // at its request, after the previous one was read.
        let answered = self.settle(session);
        if (!answered && !self.replay) || self.refused.is_some() {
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
        // The recording said it before this request, so the unit took it.
        if self.replay {
            let planned = planned.clone();
            if answered && session.say(planned.utterance) {
                self.said_now(&planned, index, outcomes);
            } else {
                self.refused = Some(index);
            }
            return;
        }
        let words = machine.voice_words().map_or(0, <[_]>::len);
        if matches!(planned.utterance, Utterance::Word(word) if usize::from(word) >= words)
            || !machine.voice_listening()
        {
            return;
        }
        // A halted session refuses; the utterance then stays unsaid.
        if !session.say(planned.utterance) {
            return;
        }
        let planned = planned.clone();
        self.said_now(&planned, index, outcomes);
    }

    /// Count an utterance that the unit took before request `index`, when
    /// its outcome counts were `outcomes`.
    fn said_now(&mut self, planned: &PlannedSay, index: u32, outcomes: VoiceOutcomes) {
        self.counted = outcomes;
        self.said.push(SaidReport {
            planned: planned.before,
            request: index,
            word: match planned.utterance {
                Utterance::Word(word) => Some(word),
                Utterance::Unmatched => None,
            },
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

    /// A recorded utterance was accepted at its request and answered
    /// by the end. It can be pending across intermediate boundaries.
    pub fn differs(&mut self, session: &CartridgeSession, last: bool) -> bool {
        let answered = self.settle(session);
        self.refused.is_some()
            || (!answered
                && (last
                    || self
                        .said
                        .last()
                        .is_some_and(|say| say.outcome == "discarded")))
    }

    /// Settle the latest utterance at the end of the run, and list the
    /// problems that fail it.
    /// `ran` is the number of requests the run performed.
    pub fn finish(&mut self, session: &CartridgeSession, ran: u32) -> Vec<String> {
        self.settle(session);
        let mut problems: Vec<String> = self
            .said
            .iter()
            .zip(&self.planned)
            .filter(|(said, _)| said.outcome != "answered")
            .map(|(said, planned)| {
                let what = if said.outcome == "discarded" {
                    "the game discarded it before reading it"
                } else {
                    "the game had not read it by the end of the run"
                };
                format!("{}: {what}", self.label(planned))
            })
            .collect();
        let unsaid = &self.planned[self.said.len()..];
        if let (Some(request), Some(planned)) = (self.refused, unsaid.first()) {
            problems.push(format!(
                "{}: the unit refused it before request {request}: it was not listening for that word, still held an unread utterance, or the game had not read the previous one",
                self.label(planned)
            ));
        }
        problems.extend(unsaid.iter().skip(usize::from(self.refused.is_some())).map(|planned| {
            if planned.before >= ran {
                format!("{}: not reached before the run ended", self.label(planned))
            } else {
                format!(
                    "{}: not said by the end of the run: the unit was not listening for that word, or an earlier utterance was unread, discarded or refused",
                    self.label(planned)
                )
            }
        }));
        problems
    }
    /// The report: the port, the dictionary as the guest loaded it, as hex
    /// bytes, each word's readable name where it has one, and each
    /// utterance.
    pub fn report(&self, session: &CartridgeSession) -> serde_json::Value {
        let dictionary = session.machine().voice_words().unwrap_or_default();
        let words: Vec<String> = dictionary
            .iter()
            .map(|word| word.iter().map(|byte| format!("{byte:02x}")).collect())
            .collect();
        let names: Vec<Option<String>> = dictionary
            .iter()
            .map(|word| voice_word_name(word))
            .collect();
        serde_json::json!({
            "port": self.port + 1,
            "dictionary": words,
            "names": names,
            "listening": session.machine().voice_listening(),
            "said": self.said,
        })
    }
}
