// SPDX-License-Identifier: GPL-3.0-or-later

//! The save states of a game, kept in the profile so that they outlast the
//! session: `states/<SHA-256 of the image as played>.state` is slot 1, and
//! `states/<SHA-256>-<slot>.state` the others. `states/<SHA-256>-end.state`
//! is where the game ended last, for the few games played last.
//! `-replaced.state` in place of `.state` is the one that a slot had before.
//!
//! The file is [`TAG`], the SHA-256 of everything after it as 64 hexadecimal
//! digits, what was [`Mounted`], the length of the cheats as a little-endian u32, the cheats
//! ([`Cheats::lines`], one per line), then [`CartridgeSnapshot::to_bytes`].
//! A core whose snapshots have the same layout can restore it, which other
//! versions often have but none promises. It is never ordinary progress, so a failed write blocks nothing.

use pinch64_sdl::recent::{Transfer, Transfers};
use std::{
    collections::VecDeque,
    fs,
    io::{self, Cursor, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    thread::JoinHandle,
    time::SystemTime,
};

use pinch64_core::{CartridgeImage, EepromMode, SnapshotBuild, SnapshotError};
use pinch64_host::{
    CartridgeSession, CartridgeSnapshot, LaunchHardware, RestoreError, cartridge_clock::WallClock,
    cheats::Cheats, replace_owned_state, settle_owned_states, sha256_hex, swap_owned_states,
    write_owned_state,
};
use pinch64_sdl::gamepad::PORTS;

use crate::{
    PakChoice, StateResult,
    names::Names,
    progress::{self, Progress},
    protection::{Protected, Protection},
    screenshot::local_time,
    state_picture::{self, Pictures, StatePicture},
};

/// The states a game can have.
pub const STATE_SLOTS: usize = 5;

/// The games that keep where they ended.
const ENDS: usize = 8;
const END: &str = "-end.state";
/// Beside an end, while a game that went on from it by itself has yet to show
/// that this works.
const TRYING: &str = "trying";

const KIND: &[u8; 6] = b"P64QST";
const TAG: &[u8; 7] = b"P64QST\x01";
pub(crate) const DIGEST: usize = 64;
pub(crate) type Digest = [u8; DIGEST];
/// More than any session's state: a full 64DD disk and every Game Boy
/// cartridge's RAM included.
const LIMIT: usize = 256 << 20;

/// What a state needs in the controllers: each port's Pak and card, and the
/// SHA-256 of each Transfer Pak's cartridge, or zeros.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mounted([u8; MOUNTED], pub(crate) Option<(usize, PakChoice)>);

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
        Self(
            parts.concat().try_into().expect("one of each for a port"),
            progress.auto_device,
        )
    }

    /// Expected mounted identity from the same resolved launch choices used
    /// by Progress::boot. A dedicated game card is still a Controller Pak
    /// on the guest bus. Only for_recent can supply a cartridge identity.
    pub(crate) fn for_launch(
        paks: [PakChoice; PORTS],
        assigned: [Option<usize>; PORTS],
        game_boys: [bool; PORTS],
    ) -> Option<Self> {
        let mut mounted = [0; MOUNTED];
        for (port, pak) in paks.into_iter().enumerate() {
            let (device, card) = match pak {
                PakChoice::Controller => (pak, assigned[port].unwrap_or(port) + 1),
                PakChoice::GameCard if port == 0 => {
                    (PakChoice::Controller, progress::GAME_CARD_INDEX + 1)
                }
                PakChoice::GameCard => return None,
                PakChoice::Transfer if game_boys[port] => return None,
                _ => (pak, 0),
            };
            mounted[port] = device as u8;
            mounted[PORTS + port] = card as u8;
        }
        Some(Self(mounted, None))
    }

    /// A recent launch knows the contents of its Transfer Paks in advance.
    /// A newly selected cartridge with no remembered identity still cannot
    /// pass the switch check.
    pub(crate) fn for_recent(
        paks: [PakChoice; PORTS],
        assigned: [Option<usize>; PORTS],
        mut inserted: [bool; PORTS],
        transfers: &Transfers,
    ) -> Option<Self> {
        let mut hashes = [[0; 32]; PORTS];
        for (port, pak) in transfers.iter().enumerate() {
            if let Some(Transfer::Cartridge { digest, clock, .. }) = pak {
                if *clock || paks[port] != PakChoice::Transfer || !inserted[port] {
                    return None;
                }
                hashes[port] = *digest;
                inserted[port] = false;
            }
        }
        let mut mounted = Self::for_launch(paks, assigned, inserted)?;
        mounted.0[2 * PORTS..].copy_from_slice(hashes.as_flattened());
        Some(mounted)
    }

    /// What these become in a session with `now`: the same slots of ports
    /// 2–4 hold a Rumble Pak ([`CartridgeSnapshot::match_rumble_paks`]).
    pub(crate) fn with_rumble_paks_of(mut self, now: Self) -> Self {
        for port in 1..PORTS {
            let (empty, rumble) = (PakChoice::NoPak as u8, PakChoice::Rumble as u8);
            if self.0[port] == empty && now.0[port] == rumble {
                self.0[port] = rumble;
            } else if self.0[port] == rumble && now.0[port] != rumble {
                self.0[port] = empty;
            }
        }
        self
    }

    // The second field is runtime authority only. The on-disk bytes and
    // every card and cartridge binding remain exact, including this port.
    pub(crate) fn change(self, now: Self) -> Option<(usize, pinch64_host::SpecialDevice)> {
        use pinch64_host::SpecialDevice::*;
        let saved = self.with_rumble_paks_of(now);
        let (port, choice) = now.1?;
        let device = match choice {
            PakChoice::Mouse => OptionalMouse,
            PakChoice::Voice => RequiredVoice,
            PakChoice::Transfer => EmptyTransfer,
            _ => return None,
        };
        let mut expected = now.0;
        expected[port] = if expected[port] == choice as u8 {
            PakChoice::NoPak as u8
        } else if expected[port] == PakChoice::NoPak as u8 {
            choice as u8
        } else {
            return None;
        };
        (saved.0 == expected).then_some((port, device))
    }

    /// Whether a state that needs these can load with `now` in the
    /// controllers, or why not.
    pub(crate) fn fits(self, now: Self) -> Result<(), StateResult> {
        let saved = self.with_rumble_paks_of(now);
        if saved.0 == now.0 || self.change(now).is_some() {
            return Ok(());
        }
        // Port 1's Pak and card. A Transfer Pak can't come out during play.
        let mut emptied = now;
        (emptied.0[0], emptied.0[PORTS]) = (PakChoice::NoPak as u8, 0);
        Err(
            if saved.0 == emptied.0
                && now.0[0] != PakChoice::Transfer as u8
                && now.0[0] != PakChoice::Mouse as u8
            {
                StateResult::TakePakOut
            } else {
                StateResult::DifferentPaks
            },
        )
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
    /// Whether this version's core or another's saved it.
    pub build: SnapshotBuild,
}

impl State {
    /// What going on from it is called.
    pub(crate) fn loaded(&self) -> StateResult {
        match self.build {
            SnapshotBuild::This => StateResult::Loaded,
            SnapshotBuild::Other => StateResult::LoadedOtherVersion,
        }
    }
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
    /// With `offer`, a Pak that the player can take out doesn't matter yet.
    fn decode(
        bytes: &[u8],
        session: &CartridgeSession,
        mounted: Mounted,
        offer: bool,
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
        let saved = Mounted(*saved, None);
        match saved.fits(mounted) {
            Ok(()) => {}
            Err(StateResult::TakePakOut) if offer => {}
            Err(refused) => return Err(refused),
        }
        let (length, rest) = rest.split_first_chunk::<4>().ok_or(damaged)?;
        let (text, snapshot) = rest
            .split_at_checked(u32::from_le_bytes(*length) as usize)
            .ok_or(damaged)?;
        let (snapshot, build) =
            CartridgeSnapshot::from_any_build(snapshot, session).map_err(|error| match error {
                RestoreError::OtherHardware => StateResult::OtherMemory,
                RestoreError::State(SnapshotError::Incompatible | SnapshotError::OtherTiming) => {
                    StateResult::OtherVersion
                }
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
            mounted: saved,
            cheats,
            earlier: true,
            build,
        })
    }
}

/// When a game ended last, the state it ended in and its picture.
pub(crate) type LeftOff = (Arc<str>, State, Option<Arc<StatePicture>>);

/// When a slot's state was saved, in local time, for each slot that has one.
pub(crate) type Saved = [Option<Arc<str>>; STATE_SLOTS];

/// Zero, or which write failed if a slot's newest state was not written. The
/// last one is for where the game ended.
pub(crate) type Unkept = [AtomicU32; STATE_SLOTS + 1];

/// Writes the newest state of each slot beside play. Saving to a slot again
/// while a write is under way leaves out all but the last two states that wait
/// for that slot, so states never pile up in memory. Dropping it waits for the newest ones.
pub(crate) struct StateFiles {
    paths: [PathBuf; STATE_SLOTS],
    /// The state that each slot's newest one replaced.
    replaced: [PathBuf; STATE_SLOTS],
    marks: Marks,
    kept: Arc<Kept>,
    /// Where the game ended last.
    end: PathBuf,
    queue: Arc<Mutex<Queue>>,
    writer: Option<JoinHandle<()>>,
    failed: Arc<Unkept>,
    pictures: Arc<Pictures>,
    /// The states there were when the game was opened.
    pub(crate) found: Saved,
    /// The slot saved last, or the first one.
    pub(crate) newest: usize,
}

/// What [`crate::Action::UndoSave`] would do.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoSave {
    #[default]
    Nothing,
    /// Put back the state that the slot's newest one replaced.
    Undo,
    /// Put back the newer state that this took out.
    Redo,
}

/// What the player said about the states.
#[derive(Clone)]
struct Marks {
    protected: Protected,
    names: Names,
}

/// What the files of each slot were when this window last looked.
#[derive(Default)]
pub(crate) struct Kept([Mutex<Files>; STATE_SLOTS]);

#[derive(Default)]
struct Files {
    /// The [`head`] of the slot's file, which tells two states apart.
    head: Option<Vec<u8>>,
    undo: UndoSave,
    protection: Protection,
    /// The head of the state whose time and picture this window shows.
    shown: Option<Vec<u8>>,
    /// The name of that state.
    name: Arc<str>,
}

impl Kept {
    pub(crate) fn name(&self, slot: usize) -> Arc<str> {
        self.0[slot].lock().unwrap().name.clone()
    }

    pub(crate) fn undo(&self, slot: usize) -> UndoSave {
        self.0[slot].lock().unwrap().undo
    }

    pub(crate) fn protection(&self, slot: usize) -> Protection {
        self.0[slot].lock().unwrap().protection
    }

    /// Whether the state that is there now is protected. This tells nothing
    /// else about it: [`StateFiles::undo_save`] still has to notice a state
    /// that another window saved.
    fn look_protection(&self, slot: usize, path: &Path, marks: &Marks) -> Protection {
        let protection = match head(path) {
            Ok(head) => marks.protected.of(slot, head.as_deref().and_then(named)),
            Err(error) => {
                report_error!("look at a save state: {error}");
                Protection::Unknown
            }
        };
        let mut files = self.0[slot].lock().unwrap();
        files.protection = protection;
        if protection != Protection::Off {
            files.undo = UndoSave::Nothing;
        }
        protection
    }

    fn look(&self, slot: usize, path: &Path, replaced: &Path, marks: &Marks) {
        let head = head(path).unwrap_or_else(|error| {
            report_error!("look at a save state: {error}");
            None
        });
        self.update(slot, head, None, path, replaced, marks);
    }

    /// After this window gave the slot a state with this head. Another one
    /// may have saved there since, which [`StateFiles::undo_save`] must see.
    fn set(&self, slot: usize, head: Option<Vec<u8>>, path: &Path, replaced: &Path, marks: &Marks) {
        let shown = Some(head.clone());
        self.update(slot, head, shown, path, replaced, marks);
    }

    /// This window shows what it last saw in the slot. No write for the slot
    /// may be under way.
    fn show(&self, slot: usize, marks: &Marks) {
        let shown = self.0[slot].lock().unwrap().head.clone();
        let name = marks.name(slot, shown.as_deref());
        let mut files = self.0[slot].lock().unwrap();
        (files.name, files.shown) = (name, shown);
    }

    /// With what this window shows from now on, if that changes.
    fn update(
        &self,
        slot: usize,
        head: Option<Vec<u8>>,
        shown: Option<Option<Vec<u8>>>,
        path: &Path,
        replaced: &Path,
        marks: &Marks,
    ) {
        let state = head.as_deref().and_then(named);
        let protection = marks.protected.of(slot, state);
        let shown = shown.map(|shown| (marks.name(slot, shown.as_deref()), shown));
        let undo = match (written(replaced), written(path)) {
            _ if protection != Protection::Off => UndoSave::Nothing,
            (None, _) => UndoSave::Nothing,
            (Some(before), Some(now)) if before > now => UndoSave::Redo,
            _ => UndoSave::Undo,
        };
        let mut files = self.0[slot].lock().unwrap();
        (files.head, files.undo, files.protection) = (head, undo, protection);
        if let Some(shown) = shown {
            (files.name, files.shown) = shown;
        }
    }
}

impl Marks {
    /// Empty for a state without a name.
    fn name(&self, slot: usize, head: Option<&[u8]>) -> Arc<str> {
        let name = self.names.of(slot, head.and_then(named));
        name.unwrap_or_default().into()
    }
}

fn written(path: &Path) -> Option<SystemTime> {
    let file = fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
    Some(file.modified().unwrap_or(SystemTime::UNIX_EPOCH))
}

/// Counts failed writes, so that each can be reported.
static FAILURES: AtomicU32 = AtomicU32::new(0);

fn failure() -> u32 {
    FAILURES.fetch_add(1, Ordering::Relaxed) + 1
}

#[derive(Default)]
struct Queue {
    /// At most two states for each slot: the newest, and the one before it,
    /// which the slot keeps as replaced.
    next: VecDeque<(usize, Arc<State>, Option<Arc<StatePicture>>)>,
    writing: bool,
}

impl Queue {
    /// In the order saved, so that the newest file is the last save.
    fn push(&mut self, slot: usize, state: Arc<State>, shown: Option<Arc<StatePicture>>) {
        let mut waiting = (0..self.next.len()).filter(|&at| self.next[at].0 == slot);
        if let (Some(oldest), Some(_)) = (waiting.next(), waiting.next()) {
            self.next.remove(oldest);
        }
        self.next.push_back((slot, state, shown));
    }
}

/// How the player shows when a state was saved.
pub(crate) fn saved_at(time: SystemTime) -> Arc<str> {
    let (date, [hour, minute, _]) = local_time(WallClock::at(time));
    format!("{date} {hour}:{minute}").into()
}

impl StateFiles {
    pub(crate) fn new(progress: &Progress, session: &CartridgeSession) -> Self {
        let digest = session.cartridge_sha256();
        let name: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let folder = progress.folder().join("states");
        let names: [String; STATE_SLOTS] = std::array::from_fn(|slot| match slot {
            0 => name.clone(),
            _ => format!("{name}-{}", slot + 1),
        });
        let paths = names
            .each_ref()
            .map(|name| folder.join(format!("{name}.state")));
        let replaced = names.map(|name| folder.join(format!("{name}-replaced.state")));
        for (path, replaced) in paths.iter().zip(&replaced) {
            settle(path, replaced);
        }
        let times = paths.each_ref().map(|path| written(path));
        // The first of equal times.
        let newest = (0..STATE_SLOTS).rev().max_by_key(|&slot| times[slot]);
        let pictures = Pictures::default();
        let kept = Kept::default();
        let marks = Marks {
            protected: Protected(folder.join(format!("{name}.protected"))),
            names: Names(folder.join(format!("{name}.names"))),
        };
        for (slot, path) in paths.iter().enumerate() {
            pictures.read(slot, path);
            kept.look(slot, path, &replaced[slot], &marks);
            kept.show(slot, &marks);
        }
        let end = folder.join(format!("{name}{END}"));
        // Here and not as a game ends, which could forget the point of the
        // game that the player opens next.
        if let Err(error) = forget_ends(&folder, &end)
            && error.kind() != io::ErrorKind::NotFound
        {
            report_error!("forget where games ended: {error}");
        }
        Self {
            end,
            found: times.map(|time| time.map(saved_at)),
            newest: newest.unwrap_or(0),
            pictures: Arc::new(pictures),
            paths,
            replaced,
            marks,
            kept: Arc::new(kept),
            queue: Arc::default(),
            writer: None,
            failed: Arc::default(),
        }
    }

    pub(crate) fn failed(&self) -> Arc<Unkept> {
        self.failed.clone()
    }

    pub(crate) fn pictures(&self) -> Arc<Pictures> {
        self.pictures.clone()
    }

    pub(crate) fn kept(&self) -> Arc<Kept> {
        self.kept.clone()
    }

    /// When the state in this slot's file was saved.
    pub(crate) fn saved(&self, slot: usize) -> Option<Arc<str>> {
        written(&self.paths[slot]).map(saved_at)
    }

    /// Whether the slot has a state that a save must not replace.
    pub(crate) fn protects(&self, slot: usize) -> bool {
        // Another window may have protected it since.
        self.look_protection(slot) != Protection::Off
    }

    /// Show the slot as its file is now, with its picture.
    pub(crate) fn show(&self, slot: usize) {
        self.look(slot);
        self.kept.show(slot, &self.marks);
        self.pictures.read(slot, &self.paths[slot]);
    }

    /// Protect the state that this window shows in the slot from replacement,
    /// or stop that. If another one is there, [`Self::show`] has to come
    /// before the player asks again.
    pub(crate) fn protect(&mut self, slot: usize, on: bool) -> StateResult {
        self.finish();
        if self.failed[slot].load(Ordering::Relaxed) != 0 {
            return StateResult::SlotFailed;
        }
        let shown = self.kept.0[slot].lock().unwrap().shown.clone();
        let Some(state) = shown.as_deref().and_then(named) else {
            report_error!("protect save state: it has no digest");
            return StateResult::SlotFailed;
        };
        let changed = self.marks.protected.set(
            slot,
            on.then_some(state),
            || Ok(head(&self.paths[slot])? == shown),
            || {
                let mut states = [None; STATE_SLOTS];
                for (state, path) in states.iter_mut().zip(&self.paths) {
                    *state = head(path)?.as_deref().and_then(named).copied();
                }
                Ok(states)
            },
        );
        if let Ok(true) = changed {
            self.knows(slot, shown);
        } else {
            self.look_protection(slot);
        }
        match changed {
            Ok(true) if on => StateResult::Protected,
            Ok(true) => StateResult::Unprotected,
            Ok(false) => StateResult::SlotChanged,
            Err(error) => {
                report_error!("protect save state: {error}");
                StateResult::SlotFailed
            }
        }
    }

    /// Name the state that this window shows in the slot, or take its name
    /// away with an empty text. As for [`Self::protect`], another one that is
    /// there has to be shown first.
    pub(crate) fn rename(&mut self, slot: usize, text: &str) -> StateResult {
        self.finish();
        if self.failed[slot].load(Ordering::Relaxed) != 0 {
            return StateResult::SlotFailed;
        }
        let shown = self.kept.0[slot].lock().unwrap().shown.clone();
        let Some(state) = shown.as_deref().and_then(named) else {
            report_error!("name save state: it has no digest");
            return StateResult::SlotFailed;
        };
        let changed = self.marks.names.set(slot, text, || {
            if head(&self.paths[slot])? != shown {
                return Ok(None);
            }
            let replaced = head(&self.replaced[slot])?;
            Ok(Some((*state, replaced.as_deref().and_then(named).copied())))
        });
        match changed {
            Ok(true) => {
                self.knows(slot, shown);
                StateResult::Renamed
            }
            Ok(false) => StateResult::SlotChanged,
            Err(error) => {
                report_error!("name save state: {error}");
                StateResult::SlotFailed
            }
        }
    }

    /// The slot had the state with this head, which this window shows.
    fn knows(&self, slot: usize, head: Option<Vec<u8>>) {
        let (path, replaced) = (&self.paths[slot], &self.replaced[slot]);
        self.kept.set(slot, head, path, replaced, &self.marks);
    }

    fn look_protection(&self, slot: usize) -> Protection {
        let path = &self.paths[slot];
        self.kept.look_protection(slot, path, &self.marks)
    }

    fn look(&self, slot: usize) {
        let (path, replaced) = (&self.paths[slot], &self.replaced[slot]);
        self.kept.look(slot, path, replaced, &self.marks);
    }

    /// Exchange the slot's state with the one before it. What this version
    /// can't load moves too, but not a damaged file. A state that another
    /// window saved there since stays until the player asks again.
    pub(crate) fn undo_save(&mut self, slot: usize) -> StateResult {
        self.finish();
        let (path, replaced) = (&self.paths[slot], &self.replaced[slot]);
        if self.failed[slot].load(Ordering::Relaxed) != 0 {
            return StateResult::SlotFailed;
        }
        // Another window may have ended while it moved them.
        settle(path, replaced);
        let before = match progress::read_file(replaced, LIMIT) {
            Ok(bytes) if intact(&bytes) => bytes,
            Ok(_) => return StateResult::EarlierUnreadable,
            Err(error) => {
                report_error!("read save state: {error}");
                return StateResult::EarlierUnreadable;
            }
        };
        let (known, undo) = {
            let files = self.kept.0[slot].lock().unwrap();
            (files.head.clone(), files.undo)
        };
        let swapped = swap_owned_states(path, replaced, || {
            let now = head(path)?;
            let protection = self
                .marks
                .protected
                .of(slot, now.as_deref().and_then(named));
            Ok(now == known
                && protection == Protection::Off
                && head(replaced)?.is_some_and(|head| before.starts_with(&head)))
        });
        if let Ok(true) = swapped {
            align_pictures(path, replaced);
            self.pictures.read(slot, path);
            let head = Some(head_of(&before).to_vec());
            self.kept.set(slot, head, path, replaced, &self.marks);
        } else {
            self.kept.look(slot, path, replaced, &self.marks);
        }
        match swapped {
            Ok(true) if undo == UndoSave::Redo => StateResult::SaveRedone,
            Ok(true) => StateResult::SaveUndone,
            Ok(false) => StateResult::SlotChanged,
            Err(error) => {
                report_error!("undo save state: {error}");
                StateResult::SlotFailed
            }
        }
    }

    pub(crate) fn read(
        &self,
        slot: usize,
        session: &CartridgeSession,
        mounted: Mounted,
    ) -> Result<State, StateResult> {
        settle(&self.paths[slot], &self.replaced[slot]);
        let bytes = read(&self.paths[slot])?;
        let state = State::decode(&bytes, session, mounted, false)?;
        // Another window may have replaced both since the game was opened.
        self.pictures.read(slot, &self.paths[slot]);
        self.knows(slot, Some(head_of(&bytes).to_vec()));
        Ok(state)
    }

    /// Where the game ended last and when, if this session can use it, now
    /// or once controller 1's Pak is out, or why not.
    pub(crate) fn left_off(
        &self,
        session: &CartridgeSession,
        mounted: Mounted,
    ) -> Result<LeftOff, StateResult> {
        let time = fs::metadata(&self.end)
            .and_then(|file| file.modified())
            .map_err(|_| StateResult::Unreadable)?;
        let state = State::decode(&read(&self.end)?, session, mounted, true)?;
        let picture = end_picture(&self.end).map(Arc::new);
        Ok((saved_at(time), state, picture))
    }

    /// The file that notes an attempt to go on by itself.
    pub(crate) fn end_mark(&self) -> PathBuf {
        self.end.with_extension(TRYING)
    }

    /// Whether there is a file with where the game ended last.
    pub(crate) fn ended(&self) -> bool {
        self.end.is_file()
    }

    /// Note that the game goes on from its end by itself. Refused if it did
    /// that before and nothing said since that it worked.
    pub(crate) fn try_end(&self) -> Result<(), StateResult> {
        match fs::File::create_new(self.end_mark()) {
            Ok(_) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                Err(StateResult::WentWrong)
            }
            Err(error) => {
                report_error!("note that a game goes on: {error}");
                Err(StateResult::Unnoted)
            }
        }
    }

    /// Going on from the end worked, or there is a new end.
    pub(crate) fn end_works(&self) {
        forget_try(&self.end);
    }

    /// Replace where the game ended last. False if that could not be
    /// written. The earlier one stays then, unless only the last step failed.
    pub(crate) fn keep_left_off(&self, state: &State, picture: Option<Arc<StatePicture>>) -> bool {
        let bytes = state.encode();
        if let Err(error) = store(&self.end, &bytes) {
            report_error!("keep where the game ended: {error}");
            return false;
        }
        let picture = picture.map(StatePicture::small);
        store_picture(&self.end, &bytes, picture.as_deref());
        forget_try(&self.end);
        true
    }

    /// Where the game ended could not be kept.
    pub(crate) fn lost_end(&self) {
        self.failed[STATE_SLOTS].store(failure(), Ordering::Relaxed);
    }

    /// Write this state, and beside it what the window showed.
    pub(crate) fn write(
        &mut self,
        slot: usize,
        state: Arc<State>,
        shown: Option<Arc<StatePicture>>,
    ) {
        let mut queue = self.queue.lock().unwrap();
        {
            let mut files = self.kept.0[slot].lock().unwrap();
            // Nothing to undo until this one is written.
            files.undo = UndoSave::Nothing;
            // The name and the picture are of the state that this replaces.
            files.name = Arc::default();
        }
        self.pictures.set(slot, None);
        queue.push(slot, state, shown);
        if queue.writing {
            return;
        }
        // The last writer has nothing left to do but return.
        let (paths, shared) = (self.paths.clone(), self.queue.clone());
        let (failed, pictures) = (self.failed.clone(), self.pictures.clone());
        let (replaced, kept) = (self.replaced.clone(), self.kept.clone());
        let marks = self.marks.clone();
        let started = std::thread::Builder::new()
            .name("save state".into())
            .spawn(move || {
                loop {
                    let (slot, state, shown) = {
                        let mut queue = shared.lock().unwrap();
                        let Some(next) = queue.next.pop_front() else {
                            queue.writing = false;
                            return;
                        };
                        next
                    };
                    // A state that can't be written still has its picture
                    // until the game ends.
                    let picture = shown.map(StatePicture::small);
                    {
                        // Unless a newer state of this slot waits.
                        let queue = shared.lock().unwrap();
                        if !queue.next.iter().any(|(waiting, ..)| *waiting == slot) {
                            pictures.set(slot, picture.clone());
                        }
                    }
                    let bytes = state.encode();
                    let (path, replaced) = (&paths[slot], &replaced[slot]);
                    let written = replace(path, replaced, &bytes, |head| {
                        marks.protected.of(slot, head) != Protection::Off
                    });
                    match &written {
                        Ok(()) => {
                            store_picture(path, &bytes, picture.as_deref());
                            let head = Some(head_of(&bytes).to_vec());
                            kept.set(slot, head, path, replaced, &marks);
                        }
                        Err(error) => {
                            report_error!("write save state: {error}");
                            // Another window may have protected the slot.
                            kept.look_protection(slot, path, &marks);
                        }
                    }
                    let result = if written.is_err() { failure() } else { 0 };
                    failed[slot].store(result, Ordering::Relaxed);
                }
            });
        match started {
            Ok(writer) => {
                queue.writing = true;
                self.writer = Some(writer);
            }
            Err(error) => {
                queue.next.clear();
                report_error!("write save state: {error}");
                self.failed[slot].store(failure(), Ordering::Relaxed);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn busy(&self) -> bool {
        self.queue.lock().unwrap().writing
    }

    #[cfg(test)]
    pub(crate) fn waiting(&self) -> bool {
        !self.queue.lock().unwrap().next.is_empty()
    }

    /// Wait until the newest states are written, or have failed.
    pub(crate) fn finish(&mut self) {
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

impl Drop for StateFiles {
    fn drop(&mut self) {
        self.finish();
    }
}

fn read(path: &Path) -> Result<Vec<u8>, StateResult> {
    progress::read_file(path, LIMIT).map_err(|error| {
        report_error!("read save state: {error}");
        StateResult::Unreadable
    })
}

/// The digest that the file of a state names, without checking it. None if
/// it is not a state that this version can read.
pub(crate) fn digest(path: &Path) -> io::Result<Option<[u8; DIGEST]>> {
    let mut head = [0; TAG.len() + DIGEST];
    match fs::metadata(path) {
        Ok(found) if found.is_file() => {}
        _ => return Ok(None),
    }
    if let Err(error) = fs::File::open(path)?.read_exact(&mut head) {
        return match error.kind() {
            io::ErrorKind::UnexpectedEof => Ok(None),
            _ => Err(error),
        };
    }
    let digest = head.strip_prefix(TAG).and_then(<[u8]>::first_chunk);
    Ok(digest.copied())
}

/// Keep where the last games ended, and this one's end whenever it was.
fn forget_ends(folder: &Path, own: &Path) -> io::Result<()> {
    let mut ends = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().ends_with(END) && entry.path() != own {
            ends.push((entry.metadata()?.modified()?, entry.path()));
        }
    }
    ends.sort_unstable_by(|a, b| b.cmp(a));
    for (_, path) in ends.iter().skip(ENDS) {
        // A picture left alone would never be found again.
        state_picture::remove(path)?;
        fs::remove_file(path)?;
        forget_try(path);
    }
    Ok(())
}

fn forget_try(end: &Path) {
    if let Err(error) = fs::remove_file(end.with_extension(TRYING))
        && error.kind() != io::ErrorKind::NotFound
    {
        report_error!("note that a game went on: {error}");
    }
}

/// The folder that keeps the progress of this game, and its state from where
/// it ended last. The digest is that of its image as it was played, after
/// any patch. A game with cheats keeps its own progress.
fn kept_end(profile: &Path, game: &[u8; 32], cheats: bool) -> (PathBuf, PathBuf) {
    let folder = if cheats {
        progress::cheats::folder(profile, *game)
    } else {
        profile.to_owned()
    };
    let name: String = game.iter().map(|byte| format!("{byte:02x}")).collect();
    let end = folder.join("states").join(format!("{name}{END}"));
    (folder, end)
}

/// The game as it was where it ended last, if that is known.
pub fn left_off_picture(profile: &Path, game: &[u8; 32], cheats: bool) -> Option<StatePicture> {
    end_picture(&kept_end(profile, game, cheats).1)
}

/// Whether to offer going on from where this game ended last without opening
/// it: the state is there, [`crate::Player::open_left_off`] can read it, and
/// nothing was saved since in the game or on the cards that it used.
/// Without a recent entry no Game Boy identity is available.
/// Opening the game checks everything.
pub fn can_go_on(profile: &Path, game: &[u8; 32], cheats: bool) -> bool {
    can_resume_recent(profile, game, cheats, None)
}

/// A remembered cartridge can come back with the game. The actual open checks
/// its bytes and the complete state against current progress under the save locks.
pub fn can_resume_recent(
    profile: &Path,
    game: &[u8; 32],
    cheats: bool,
    transfers: Option<&Transfers>,
) -> bool {
    let (folder, end) = kept_end(profile, game, cheats);
    let offered = progress::console::load(profile, *game)
        .and_then(|console| go_on_from(&folder, &end, *game, console, None, transfers));
    offered.unwrap_or_else(|error| {
        if !matches!(
            error.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof
        ) {
            report_error!("look at where the game ended: {error}");
        }
        false
    })
}

/// The offered point must still have an intact envelope and suitable launch
/// hardware and resolved accessory slots. Decode against the selected image
/// before ending play. The real open still checks live saves and the renderer.
pub(crate) fn preflight_left_off(
    profile: &Path,
    image: CartridgeImage,
    cheats: bool,
    hardware: LaunchHardware,
    mounted: Mounted,
    cartridges: [Option<pinch64_host::GameBoyCartridge>; PORTS],
) -> bool {
    let game = image.sha256();
    let (folder, end) = kept_end(profile, &game, cheats);
    let check = || -> io::Result<bool> {
        let before = fs::metadata(&end)?;
        let time = before.modified()?;
        if !before.is_file() || before.len() > LIMIT as u64 {
            return Ok(false);
        }
        let bytes = progress::read_file(&end, LIMIT)?;
        let after = fs::metadata(&end)?;
        // Check the header and decode the same bytes,
        // not a second open of a possibly replaced file. A later change
        // still has to pass the actual open/restore.
        if !after.is_file()
            || before.len() != after.len()
            || after.len() != bytes.len() as u64
            || time != after.modified()?
        {
            return Ok(false);
        }
        if !go_on_reader(
            Cursor::new(&bytes),
            time,
            &folder,
            game,
            hardware.console,
            Some((hardware, mounted)),
            None,
        )? {
            return Ok(false);
        }
        // A matching layout can still contain obsolete Fast timing. Use
        // the ordinary decoder with no save files, guest steps or writes.
        let [first, others @ ..] =
            cartridges.map(|cart| cart.map(|c| pinch64_host::Accessory::TransferPak(Some(c))));
        let Ok(mut session) = CartridgeSession::boot_image_to_play(image, None, hardware, first)
        else {
            return Ok(false);
        };
        for (port, cart) in (1..).zip(others) {
            if cart.is_some() && !session.set_extra_accessory(port, cart) {
                return Ok(false);
            }
        }
        Ok(State::decode(&bytes, &session, mounted, false).is_ok())
    };
    check().unwrap_or(false)
}

/// After ending the departing game, its save can have changed a shared
/// card or the destination settings can have changed. Check the small
/// header and freshness before opening any progress. The actual restore
/// checks the complete envelope, payload and mounted progress, so do not
/// reread the entire state here just to repeat that check.
pub(crate) fn launch_left_off(
    profile: &Path,
    game: &[u8; 32],
    cheats: bool,
    hardware: LaunchHardware,
    mounted: Mounted,
) -> bool {
    let (folder, end) = kept_end(profile, game, cheats);
    go_on_from(
        &folder,
        &end,
        *game,
        hardware.console,
        Some((hardware, mounted)),
        None,
    )
    .unwrap_or(false)
}

fn go_on_from(
    folder: &Path,
    end: &Path,
    game: [u8; 32],
    console: crate::ConsoleChoices,
    expected: Option<(LaunchHardware, Mounted)>,
    transfers: Option<&Transfers>,
) -> io::Result<bool> {
    // Opening a pipe or a device could wait forever.
    let kept = fs::metadata(end)?;
    if !kept.is_file() {
        return Ok(false);
    }
    go_on_reader(
        fs::File::open(end)?,
        kept.modified()?,
        folder,
        game,
        console,
        expected,
        transfers,
    )
}

fn go_on_reader(
    mut file: impl Read + Seek,
    time: SystemTime,
    folder: &Path,
    game: [u8; 32],
    console: crate::ConsoleChoices,
    expected: Option<(LaunchHardware, Mounted)>,
    transfers: Option<&Transfers>,
) -> io::Result<bool> {
    let mut tag = [0; TAG.len()];
    file.read_exact(&mut tag)?;
    if tag != *TAG {
        return Ok(false);
    }
    file.seek(SeekFrom::Current(DIGEST as i64))?;
    let mut mounted = [0; MOUNTED];
    file.read_exact(&mut mounted)?;
    let mut cheats = [0; 4];
    file.read_exact(&mut cheats)?;
    file.seek(SeekFrom::Current(u32::from_le_bytes(cheats).into()))?;
    let mut head = Vec::new();
    file.take(CartridgeSnapshot::HEAD_BYTES as u64)
        .read_to_end(&mut head)?;
    if !CartridgeSnapshot::written_by(&head).is_some_and(|(_, hardware)| {
        hardware.console == console
            && hardware.eeprom_mode == EepromMode::Timed
            && expected.is_none_or(|(expected, _)| hardware == expected)
    }) {
        return Ok(false);
    }
    // A switch must not retire the live game merely to discover that the
    // destination requires a different card or an accessory to be removed.
    // The ordinary Home or Pause continuation can still offer TakePakOut.
    if expected.is_some_and(|(_, expected)| Mounted(mounted, None).fits(expected).is_err()) {
        return Ok(false);
    }
    let (cards, game_boys) = mounted[PORTS..].split_at(PORTS);
    if expected.is_none() {
        for (port, saved) in game_boys.as_chunks::<32>().0.iter().enumerate() {
            if let Some(ports) = transfers
                && ports[port].is_some() != (mounted[port] == PakChoice::Transfer as u8)
                // Auto leaves no recent override for an empty Transfer Pak.
                // The actual launch still verifies every mounted slot.
                && !(ports[port].is_none() && pinch64_host::AutoPak::recorded_device(
                    pinch64_host::AutoPakGame { sha256: game, has_save: true, uses_rumble: false, pak_extras: false },
                    [true; PORTS],
                ) == Some((port, pinch64_host::SpecialDevice::EmptyTransfer)))
            {
                return Ok(false);
            }
            let digest = match transfers.and_then(|ports| ports[port].as_ref()) {
                // Timer progress includes the exact guest tick.
                Some(Transfer::Cartridge { clock: true, .. }) => return Ok(false),
                Some(Transfer::Cartridge { digest, .. }) => *digest,
                _ => [0; 32],
            };
            if *saved != digest {
                return Ok(false);
            }
        }
    }
    // An end is kept after everything else is written.
    progress::written_since(time, folder, game, console.save, cards, game_boys).map(|since| !since)
}

fn end_picture(end: &Path) -> Option<StatePicture> {
    state_picture::load(end).unwrap_or_else(|error| {
        report_error!("read a state's picture: {error}");
        None
    })
}

/// Keep the picture beside the state that these bytes were written for.
fn store_picture(state: &Path, bytes: &[u8], picture: Option<&StatePicture>) {
    let digest = bytes[TAG.len()..].first_chunk().expect("encoded");
    if let Err(error) = state_picture::store(state, digest, picture) {
        report_error!("write a state's picture: {error}");
    }
}

/// Write a slot's state and keep the one before it, unless that is protected.
fn replace(
    path: &Path,
    replaced: &Path,
    bytes: &[u8],
    protected: impl FnOnce(Option<&Digest>) -> bool,
) -> io::Result<()> {
    prepare(path)?;
    // A damaged state must not cost the good one before it either.
    let damaged = if replaced.is_file() {
        let now = progress::read_file(path, LIMIT).ok();
        now.filter(|now| !intact(now))
    } else {
        None
    };
    let written = replace_owned_state(path, replaced, bytes, || {
        let head = head(path)?;
        if protected(head.as_deref().and_then(named)) {
            return Err(io::Error::other("another window protected the slot"));
        }
        // Nor must saving the same point again.
        let spare = [Some(bytes), damaged.as_deref()].map(|bytes| bytes.map(head_of));
        Ok(head.is_some_and(|head| !spare.contains(&Some(&head))))
    });
    align_pictures(path, replaced);
    written.map_err(io::Error::other)
}

/// Finish what the end of a process interrupted among a slot's files.
fn settle(path: &Path, replaced: &Path) {
    if let Err(error) = settle_owned_states(path, replaced) {
        report_error!("settle a slot's states: {error}");
    }
    align_pictures(path, replaced);
}

fn align_pictures(path: &Path, replaced: &Path) {
    if let Err(error) = state_picture::align(path, replaced) {
        report_error!("move a state's picture: {error}");
    }
}

/// The start of a state's file, up to the end of its digest. None if there
/// is no file.
fn head(path: &Path) -> io::Result<Option<Vec<u8>>> {
    // Opening a pipe or a device could wait forever.
    match fs::metadata(path) {
        Ok(found) if found.is_file() => {}
        // Neither can there be one below a file.
        Err(error)
            if !matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Err(error);
        }
        _ => return Ok(None),
    }
    let mut head = Vec::new();
    fs::File::open(path)?
        .take((TAG.len() + DIGEST) as u64)
        .read_to_end(&mut head)?;
    Ok(Some(head))
}

/// The same of a file with these bytes.
fn head_of(bytes: &[u8]) -> &[u8] {
    &bytes[..bytes.len().min(TAG.len() + DIGEST)]
}

/// The digest in the start of a state's file, also of another version's.
fn named(head: &[u8]) -> Option<&Digest> {
    let (tag, digest) = head.split_at_checked(TAG.len())?;
    let digest = digest.first_chunk()?;
    (tag.starts_with(KIND) && digest.iter().all(u8::is_ascii_hexdigit)).then_some(digest)
}

/// Whether a state's file is whole, as far as this version can tell.
fn intact(bytes: &[u8]) -> bool {
    match bytes.strip_prefix(TAG) {
        Some(rest) => rest
            .split_first_chunk::<DIGEST>()
            .is_some_and(|(digest, rest)| digest[..] == *sha256_hex(rest).as_bytes()),
        None => bytes.starts_with(KIND),
    }
}

fn prepare(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path.parent().expect("states have a folder"))?;
    #[cfg(unix)]
    progress::sync_media_directory_entry(path)?;
    Ok(())
}

fn store(path: &Path, bytes: &[u8]) -> io::Result<()> {
    prepare(path)?;
    write_owned_state(path, bytes).map_err(io::Error::other)
}
