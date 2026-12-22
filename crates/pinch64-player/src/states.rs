// SPDX-License-Identifier: GPL-3.0-or-later

//! The save state of a game, kept in the profile so that it outlasts the
//! session: `states/<SHA-256 of the image as played>.state`, one per game.
//!
//! The file is [`TAG`], the SHA-256 of everything after it as 64 hexadecimal
//! digits, each port's Pak and card, the length of the cheats as a little-endian u32, the cheats
//! ([`Cheats::lines`], one per line), then [`CartridgeSnapshot::to_bytes`].
//! Only a core built from the same sources can restore the snapshot. It is
//! never ordinary progress, so a failed write blocks nothing.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
};

use pinch64_core::SnapshotError;
use pinch64_host::{
    CartridgeSession, CartridgeSnapshot, RestoreError, cheats::Cheats, sha256_hex,
    write_owned_state,
};
use pinch64_sdl::gamepad::PORTS;

use crate::{PakChoice, StateResult, progress};

const KIND: &[u8; 6] = b"P64QST";
const TAG: &[u8; 7] = b"P64QST\x01";
const DIGEST: usize = 64;
/// More than any session's state: a full 64DD disk and every Game Boy
/// cartridge's RAM included.
const LIMIT: usize = 256 << 20;

/// One point of a session to come back to.
pub(crate) struct State {
    pub snapshot: CartridgeSnapshot,
    pub paks: [PakChoice; PORTS],
    pub cards: [u8; PORTS],
    /// The cheats it was saved with.
    pub cheats: Option<Cheats>,
    /// Whether it was read from the profile, so real time has passed since.
    pub earlier: bool,
}

impl State {
    fn encode(&self) -> Vec<u8> {
        let cheats: String = self
            .cheats
            .iter()
            .flat_map(Cheats::lines)
            .flat_map(|line| [line, "\n"])
            .collect();
        let mut bytes = TAG.to_vec();
        bytes.extend([0; DIGEST]);
        bytes.extend(self.paks.map(|pak| pak as u8));
        bytes.extend(self.cards);
        bytes.extend((cheats.len() as u32).to_le_bytes());
        bytes.extend(cheats.as_bytes());
        bytes.extend(self.snapshot.to_bytes());
        let (head, rest) = bytes.split_at_mut(TAG.len() + DIGEST);
        head[TAG.len()..].copy_from_slice(sha256_hex(rest).as_bytes());
        bytes
    }

    /// Decode [`Self::encode`] for `session`, or say why it can't load.
    fn decode(
        bytes: &[u8],
        session: &CartridgeSession,
        paks: [PakChoice; PORTS],
        cards: [u8; PORTS],
    ) -> Result<Self, StateResult> {
        let damaged = StateResult::Unreadable;
        let Some(rest) = bytes.strip_prefix(TAG) else {
            return Err(if bytes.starts_with(KIND) {
                StateResult::OtherVersion
            } else {
                damaged
            });
        };
        let (digest, rest) = rest.split_first_chunk::<DIGEST>().ok_or(damaged)?;
        if digest[..] != *sha256_hex(rest).as_bytes() {
            return Err(damaged);
        }
        let (saved_paks, rest) = rest.split_first_chunk::<PORTS>().ok_or(damaged)?;
        let (saved_cards, rest) = rest.split_first_chunk::<PORTS>().ok_or(damaged)?;
        // Before the snapshot, which names Game Boy cartridges it needs.
        if *saved_paks != paks.map(|pak| pak as u8) || *saved_cards != cards {
            return Err(StateResult::DifferentPaks);
        }
        let (length, rest) = rest.split_first_chunk::<4>().ok_or(damaged)?;
        let (text, snapshot) = rest
            .split_at_checked(u32::from_le_bytes(*length) as usize)
            .ok_or(damaged)?;
        let snapshot =
            CartridgeSnapshot::from_bytes(snapshot, session).map_err(|error| match error {
                RestoreError::OtherHardware => StateResult::OtherMemory,
                RestoreError::State(SnapshotError::Incompatible) => StateResult::OtherVersion,
                _ => damaged,
            })?;
        let rdram = if session.hardware().expansion_pak {
            8 << 20
        } else {
            4 << 20
        };
        let cheats = match std::str::from_utf8(text) {
            Ok("") => None,
            Ok(text) => Some(Cheats::parse(text, rdram).map_err(|_| StateResult::OtherVersion)?),
            Err(_) => return Err(damaged),
        };
        Ok(Self {
            snapshot,
            paks,
            cards,
            cheats,
            earlier: true,
        })
    }
}

/// Writes the newest state beside play. Saving again while a write is under
/// way replaces what waits, so states never pile up in memory. Dropping it
/// waits for the newest one.
pub(crate) struct StateFile {
    path: PathBuf,
    queue: Arc<Mutex<Queue>>,
    writer: Option<JoinHandle<()>>,
    /// Whether the newest state could not be written.
    failed: Arc<AtomicBool>,
}

#[derive(Default)]
struct Queue {
    next: Option<Arc<State>>,
    writing: bool,
}

impl StateFile {
    pub(crate) fn new(folder: &Path, session: &CartridgeSession) -> Self {
        let digest = session.cartridge_sha256();
        let name: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        Self {
            path: folder.join("states").join(name + ".state"),
            queue: Arc::default(),
            writer: None,
            failed: Arc::default(),
        }
    }

    pub(crate) fn exists(&self) -> bool {
        self.path.is_file()
    }

    pub(crate) fn failed(&self) -> Arc<AtomicBool> {
        self.failed.clone()
    }

    pub(crate) fn read(
        &self,
        session: &CartridgeSession,
        paks: [PakChoice; PORTS],
        cards: [u8; PORTS],
    ) -> Result<State, StateResult> {
        let bytes = progress::read_file(&self.path, LIMIT).map_err(|error| {
            report_error!("read save state: {error}");
            StateResult::Unreadable
        })?;
        State::decode(&bytes, session, paks, cards)
    }

    pub(crate) fn write(&mut self, state: Arc<State>) {
        let mut queue = self.queue.lock().unwrap();
        queue.next = Some(state);
        if queue.writing {
            return;
        }
        // The last writer has nothing left to do but return.
        let (path, shared, failed) = (self.path.clone(), self.queue.clone(), self.failed.clone());
        let started = std::thread::Builder::new()
            .name("save state".into())
            .spawn(move || {
                loop {
                    let state = {
                        let mut queue = shared.lock().unwrap();
                        let Some(state) = queue.next.take() else {
                            queue.writing = false;
                            return;
                        };
                        state
                    };
                    let written = store(&path, &state.encode());
                    if let Err(error) = &written {
                        report_error!("write save state: {error}");
                    }
                    failed.store(written.is_err(), Ordering::Relaxed);
                }
            });
        match started {
            Ok(writer) => {
                queue.writing = true;
                self.writer = Some(writer);
            }
            Err(error) => {
                queue.next = None;
                report_error!("write save state: {error}");
                self.failed.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Wait until the newest state is written, or has failed.
    pub(crate) fn finish(&mut self) {
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

impl Drop for StateFile {
    fn drop(&mut self) {
        self.finish();
    }
}

fn store(path: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::create_dir_all(path.parent().expect("states have a folder"))?;
    #[cfg(unix)]
    progress::sync_media_directory_entry(path)?;
    write_owned_state(path, bytes).map_err(io::Error::other)
}
