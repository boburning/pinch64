// SPDX-License-Identifier: GPL-3.0-or-later

//! The save state of a game, kept in the profile so that it outlasts the
//! session: `states/<SHA-256 of the image as played>.state`, one per game.
//!
//! The file is [`TAG`], the SHA-256 of everything after it as 64 hexadecimal
//! digits, what was [`Mounted`], the length of the cheats as a little-endian u32, the cheats
//! ([`Cheats::lines`], one per line), then [`CartridgeSnapshot::to_bytes`].
//! Only a core built from the same sources can restore the snapshot. It is
//! never ordinary progress, so a failed write blocks nothing.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    thread::JoinHandle,
};

use pinch64_core::SnapshotError;
use pinch64_host::{
    CartridgeSession, CartridgeSnapshot, RestoreError, cheats::Cheats, sha256_hex,
    write_owned_state,
};
use pinch64_sdl::gamepad::PORTS;

use crate::{
    PakChoice, StateResult,
    progress::{self, Progress},
};

const KIND: &[u8; 6] = b"P64QST";
const TAG: &[u8; 7] = b"P64QST\x01";
const DIGEST: usize = 64;
/// More than any session's state: a full 64DD disk and every Game Boy
/// cartridge's RAM included.
const LIMIT: usize = 256 << 20;

/// What a state needs in the controllers: each port's Pak and card, and the
/// SHA-256 of each Transfer Pak's cartridge, or zeros.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mounted([u8; MOUNTED]);

const MOUNTED: usize = PORTS * (1 + 1 + 32);

impl Mounted {
    pub(crate) fn new(session: &CartridgeSession, progress: &Progress) -> Self {
        let paks = PakChoice::installed(session).map(|pak| pak as u8);
        let game_boys = std::array::from_fn::<_, PORTS, _>(|port| {
            progress::transfer_pak(session, port)
                .flatten()
                .map_or([0; 32], |cartridge| *cartridge.rom_sha256())
        });
        let parts = [&paks[..], &progress.cards(), game_boys.as_flattened()];
        Self(parts.concat().try_into().expect("one of each for a port"))
    }
}

/// One point of a session to come back to.
pub(crate) struct State {
    pub snapshot: CartridgeSnapshot,
    pub mounted: Mounted,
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
        bytes.extend(self.mounted.0);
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
        mounted: Mounted,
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
        let (saved, rest) = rest.split_first_chunk::<MOUNTED>().ok_or(damaged)?;
        // Before the snapshot, which reports a missing Game Boy cartridge
        // as it does another build.
        if *saved != mounted.0 {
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
            mounted,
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
    /// Zero, or which write failed if the newest state was not written.
    failed: Arc<AtomicU32>,
    /// Whether there was a state when the game was opened.
    pub(crate) found: bool,
}

/// Counts failed writes, so that each can be reported.
static FAILURES: AtomicU32 = AtomicU32::new(0);

fn failure() -> u32 {
    FAILURES.fetch_add(1, Ordering::Relaxed) + 1
}

#[derive(Default)]
struct Queue {
    next: Option<Arc<State>>,
    writing: bool,
}

impl StateFile {
    pub(crate) fn new(progress: &Progress, session: &CartridgeSession) -> Self {
        let digest = session.cartridge_sha256();
        let name: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = progress.folder().join("states").join(name + ".state");
        Self {
            found: path.is_file(),
            path,
            queue: Arc::default(),
            writer: None,
            failed: Arc::default(),
        }
    }

    pub(crate) fn failed(&self) -> Arc<AtomicU32> {
        self.failed.clone()
    }

    pub(crate) fn read(
        &self,
        session: &CartridgeSession,
        mounted: Mounted,
    ) -> Result<State, StateResult> {
        let bytes = progress::read_file(&self.path, LIMIT).map_err(|error| {
            report_error!("read save state: {error}");
            StateResult::Unreadable
        })?;
        State::decode(&bytes, session, mounted)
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
                    let result = if written.is_err() { failure() } else { 0 };
                    failed.store(result, Ordering::Relaxed);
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
                self.failed.store(failure(), Ordering::Relaxed);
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
