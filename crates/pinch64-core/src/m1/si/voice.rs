// SPDX-License-Identifier: GPL-3.0-or-later

//! A virtual Voice Recognition Unit (NUS-020) in a controller port.
//!
//! No hardware capture or public specification describes the unit's
//! protocol. Pinch64 derives the packets, CRCs and fields from what the
//! guest library sends and checks (decompals ultralib `src/voice`, the
//! `__osVoice*` functions). Only those packets are qualified: other
//! commands, lengths, addresses and four-byte commands are unsupported.
//! The unit does not listen to a microphone. The host says which dictionary
//! word, or none, the player said, at a request boundary.

use super::controller_pak::{data_crc, valid_address_crc};
use super::joybus::{self, RESET_INFO};

/// Joybus device type bytes of the unit, as `__osVoiceGetStatus` expects.
const IDENTITY: [u8; 2] = [0x00, 0x01];
/// The controller button read, which the unit does not answer.
const READ: u8 = 0x01;
/// Read 36 bytes of recognition result (`CONT_CMD_READ36_VOICE`).
const READ36: u8 = 0x09;
/// Write 20 bytes of dictionary data (`CONT_CMD_WRITE20_VOICE`).
const WRITE20: u8 = 0x0a;
/// Read the command status and error code (`CONT_CMD_READ2_VOICE`).
const READ2: u8 = 0x0b;
/// Write a four-byte command (`CONT_CMD_WRITE4_VOICE`).
const WRITE4: u8 = 0x0c;
/// Write one byte to the A/D converter (`CONT_CMD_SWRITE_VOICE`).
const SWRITE: u8 = 0x0d;

/// The four-byte commands the guest library writes, in PIF byte order.
const INIT: [u8; 4] = [0x00, 0x00, 0x01, 0x00];
const START: [u8; 4] = [0x05, 0x00, 0x00, 0x00];
const RESULT: [u8; 4] = [0x00, 0x00, 0x06, 0x00];
const STOP: [u8; 4] = [0x00, 0x00, 0x07, 0x00];
/// `osVoiceClearDictionary` writes `02 00 NN 00` for NN words.
const CLEAR: u8 = 0x02;

/// `osVoiceSetWord` and `osVoiceMaskDictionary` block markers.
const SET_WORD: u16 = 3;
const MASK: u16 = 4;
/// Bytes of dictionary data the unit keeps between status reads.
const BLOCK_BYTES: usize = 80;

/// `VOICE_STATUS_*` values the READ2 status byte carries in bits 0–2.
const READY: u8 = 0;
const LISTENING: u8 = 1;
const HEARD: u8 = 7;

/// READ2 error codes, which `__osVoiceCheckResult` shifts into bits 8–15.
const MEMORY_FULL: u8 = 0x01;
const BAD_WORD: u8 = 0x02;

/// The answer that means no dictionary word matched.
const NO_MATCH: u16 = 0x7fff;
/// Nominal level, signal-to-noise and duration reported with an answer.
/// No measurement gives these; they only need to be free of warnings.
const LEVEL: u16 = 3_000;
const SIGNAL_TO_NOISE: u16 = 3_000;
const DURATION: u16 = 800;

/// What the host says the player said while the unit listened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Utterance {
    /// The dictionary word at this index, counted from 0 in loading order.
    Word(u16),
    /// Speech that matched no word.
    Unmatched,
}

#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Voice {
    /// The `VOICE_STATUS_*` of the last command.
    status: u8,
    /// The READ2 error code of the last command.
    error: u8,
    /// Words the last clear made room for.
    capacity: u8,
    /// Dictionary words in loading order, as the guest passed them.
    words: Vec<Box<[u8]>>,
    /// The last dictionary mask pattern.
    mask: Option<Box<[u8]>>,
    /// Dictionary data written since the last READ2, newest last.
    block: Vec<u8>,
    /// What the player said since listening started.
    heard: Option<Utterance>,
    /// The answer that RESULT prepared for READ36.
    answer: Option<Utterance>,
    /// The last byte written to the A/D converter.
    converter: u8,
    /// Utterances READ36 delivered, and utterances a command or reset
    /// discarded before that, since the unit was plugged in.
    delivered: u32,
    discarded: u32,
}

/// What became of the utterances the unit heard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VoiceOutcomes {
    /// Answers the guest read.
    pub delivered: u32,
    /// Utterances init, start, stop or a reset discarded before the guest
    /// read them.
    pub discarded: u32,
}

/// Whether the unit answers this packet. `data` holds the transmitted
/// bytes after the command.
pub(super) fn supported(tx: u8, rx: u8, command: u8, data: &[u8]) -> bool {
    // ultralib addresses every voice transfer at 0, whose codeword is 0.
    let at_zero = data.get(..2) == Some(&[0, 0]);
    match (tx, rx, command) {
        // The library's four-port READ includes the unit's port.
        (1, 1.., 0 | READ | RESET_INFO) => true,
        (3, 37, READ36) | (3, 3, READ2) | (23, 1, WRITE20) => at_zero,
        (7, 1, WRITE4) => {
            at_zero
                && match data[2..] {
                    [CLEAR, 0, _, 0] => true,
                    ref command => [INIT, START, RESULT, STOP].iter().any(|c| c == command),
                }
        }
        // The library sends the data byte as an address codeword.
        (3, 1, SWRITE) => valid_address_crc(u16::from_be_bytes([data[0], data[1]])),
        _ => false,
    }
}

/// Whether `command` is one of the unit's own transfers, which nominal
/// timing prices by the bytes on the wire.
pub(super) fn is_voice_transfer(command: u8) -> bool {
    matches!(command, READ36..=SWRITE)
}

impl Voice {
    /// Run a packet that [`supported`] accepted.
    pub(super) fn exchange(&mut self, packet: &mut [u8]) {
        let tx = usize::from(packet[0] & 0x3f);
        let command = packet[2];
        let data = packet[3..2 + tx].to_vec();
        match command {
            // No capture shows a reply. Like a Joybus device given a command
            // it lacks, the unit stays silent and the PIF reports no
            // response, as for an empty port.
            READ => packet[1] |= 0x80,
            RESET_INFO | 0 => {
                if command == RESET_INFO {
                    let discarded =
                        self.discarded + u32::from(self.heard.is_some() || self.answer.is_some());
                    *self = Self {
                        delivered: self.delivered,
                        discarded,
                        ..Self::default()
                    };
                }
                joybus::receive(packet, &[IDENTITY[0], IDENTITY[1], 0]);
            }
            READ36 => {
                let mut reply = [0; 37];
                reply[..36].copy_from_slice(&self.result());
                reply[36] = data_crc(&reply[..36]);
                joybus::receive(packet, &reply);
                if self.answer.take().is_some() {
                    // The unit listens again once its answer is read.
                    self.status = LISTENING;
                    self.delivered += 1;
                }
            }
            WRITE20 => {
                let payload = &data[2..];
                self.block.extend_from_slice(payload);
                let excess = self.block.len().saturating_sub(BLOCK_BYTES);
                self.block.drain(..excess);
                joybus::receive(packet, &[data_crc(payload)]);
            }
            READ2 => {
                self.load_block();
                let reply = [self.status, self.error];
                joybus::receive(packet, &[reply[0], reply[1], data_crc(&reply)]);
            }
            WRITE4 => {
                let payload: [u8; 4] = data[2..].try_into().expect("four-byte command");
                self.command(payload);
                joybus::receive(packet, &[data_crc(&payload)]);
            }
            SWRITE => {
                self.converter = data[0];
                // Bit 0 reports an error; a valid codeword has none.
                joybus::receive(packet, &[0]);
            }
            _ => unreachable!("unsupported voice command {command:#04x}"),
        }
    }

    fn command(&mut self, payload: [u8; 4]) {
        self.block.clear();
        self.error = 0;
        match payload {
            STOP => {
                self.status = READY;
                self.discard();
            }
            INIT | START => {
                self.status = LISTENING;
                self.discard();
            }
            RESULT => {
                // A repeated result command keeps the prepared answer.
                if let Some(heard) = self.heard.take() {
                    self.answer = Some(heard);
                }
                self.status = READY;
            }
            [CLEAR, 0, words, 0] => {
                self.capacity = words;
                self.words.clear();
                self.mask = None;
            }
            _ => unreachable!("unsupported four-byte voice command"),
        }
    }

    /// Apply the dictionary data written since the last READ2. The block
    /// holds little-endian halfwords: leading zeros, then a marker. A word
    /// follows a zero halfword and ends at a zero halfword in the last
    /// position; a mask pattern fills the rest of its block.
    fn load_block(&mut self) {
        if self.block.is_empty() {
            return;
        }
        let block = std::mem::take(&mut self.block);
        let halfwords: Vec<u16> = block
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect();
        let start = halfwords.iter().position(|&h| h != 0);
        self.error = match start.map(|start| (halfwords[start], start)) {
            Some((SET_WORD, start)) => match &halfwords[start + 1..] {
                [0, word @ .., 0] if !word.is_empty() && !word.contains(&0) => {
                    if self.words.len() >= usize::from(self.capacity) {
                        MEMORY_FULL
                    } else {
                        let bytes = word.iter().flat_map(|h| h.to_be_bytes()).collect();
                        self.words.push(bytes);
                        0
                    }
                }
                _ => BAD_WORD,
            },
            Some((MASK, start)) => {
                let pattern = block[2 * start + 2..].into();
                self.mask = Some(pattern);
                0
            }
            _ => BAD_WORD,
        };
    }

    /// The 36 result bytes READ36 returns, in the layout `osVoiceGetReadData`
    /// decodes.
    fn result(&self) -> [u8; 36] {
        let mut answers = [(NO_MATCH, 0u16); 5];
        let mut count = 0;
        if let Some(Utterance::Word(index)) = self.answer {
            answers[0] = (index, 0);
            count = 1;
        }
        let mut bytes = [0; 36];
        let fields = [LEVEL, SIGNAL_TO_NOISE, DURATION];
        bytes[6] = count;
        for (slot, value) in bytes[8..14].as_chunks_mut::<2>().0.iter_mut().zip(fields) {
            slot.copy_from_slice(&value.to_le_bytes());
        }
        for (slot, (answer, distance)) in
            bytes[14..34].as_chunks_mut::<4>().0.iter_mut().zip(answers)
        {
            slot[..2].copy_from_slice(&answer.to_le_bytes());
            slot[2..].copy_from_slice(&distance.to_le_bytes());
        }
        bytes[34] = self.status;
        bytes
    }

    /// Drop anything heard and not yet read: recognition starts over.
    fn discard(&mut self) {
        let heard = self.heard.take().is_some();
        let answer = self.answer.take().is_some();
        self.discarded += u32::from(heard || answer);
    }

    pub(super) fn outcomes(&self) -> VoiceOutcomes {
        VoiceOutcomes {
            delivered: self.delivered,
            discarded: self.discarded,
        }
    }

    /// Hear `utterance` while listening. Returns `false`, changing
    /// nothing, when the unit is not listening, it has already heard
    /// something, or the word index is outside the dictionary.
    pub(super) fn hear(&mut self, utterance: Utterance) -> bool {
        let known = match utterance {
            Utterance::Word(index) => usize::from(index) < self.words.len(),
            Utterance::Unmatched => true,
        };
        if self.status != LISTENING || self.heard.is_some() || !known {
            return false;
        }
        self.heard = Some(utterance);
        self.status = HEARD;
        true
    }

    pub(super) fn listening(&self) -> bool {
        self.status == LISTENING && self.heard.is_none()
    }

    pub(super) fn words(&self) -> &[Box<[u8]>] {
        &self.words
    }

    pub(super) fn encode(&self, output: &mut Vec<u8>) {
        output.extend([self.status, self.error, self.capacity, self.converter]);
        output.extend(self.delivered.to_be_bytes());
        output.extend(self.discarded.to_be_bytes());
        output.extend((self.words.len() as u16).to_be_bytes());
        for word in &self.words {
            output.push(word.len() as u8);
            output.extend(word.iter());
        }
        let mask = self.mask.as_deref().unwrap_or_default();
        output.push(u8::from(self.mask.is_some()));
        output.push(mask.len() as u8);
        output.extend(mask);
        output.push(self.block.len() as u8);
        output.extend(&self.block);
        for utterance in [self.heard, self.answer] {
            output.extend(match utterance {
                None => [0, 0, 0],
                Some(Utterance::Unmatched) => [1, 0, 0],
                Some(Utterance::Word(index)) => {
                    let [high, low] = index.to_be_bytes();
                    [2, high, low]
                }
            });
        }
    }
}
