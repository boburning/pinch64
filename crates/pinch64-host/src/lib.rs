// SPDX-License-Identifier: GPL-3.0-or-later

//! Host-side support shared by the Pinch64 adapters.
//!
//! The guest machine, its time and its state belong to `pinch64-core`. This crate
//! holds the small amount of adapter logic that the desktop, libretro and
//! headless adapters would otherwise duplicate: the M1 direct-load session
//! (load, reset, one guest field per request, halting), its saved-state
//! envelope, the RGBA5551 → XRGB8888 host conversion, the cartridge
//! session ([`CartridgeSession`]), host audio resampling with queue steering
//! ([`Resampler`], [`QueueSteering`]), per-field controller scripts ([`script`]),
//! and shared helpers for field pacing and writing save bytes.
//! It has no host-platform dependencies except, with the optional `rdp` feature,
//! paraLLEl-RDP and Vulkan through `pinch64-rdp`. Adapters choose when to pace,
//! own presentation and I/O devices, and choose where to store state and saves.

#![forbid(unsafe_code)]

mod audio;
mod cartridge;
pub mod cartridge_clock;
pub mod cheats;
#[cfg(feature = "archive-content")]
pub mod content;
#[cfg(feature = "rdp")]
mod draws;
pub mod game_boy_save;
mod game_card;
mod input;
#[cfg(feature = "archive-content")]
pub mod library;
pub mod movie;
pub mod native_path;
mod pacing;
mod pak_space;
pub mod patch;
mod ports;
#[cfg(feature = "rdp")]
mod render;
mod rumble_games;
pub mod save_file;
pub mod save_migration;
pub mod script;
pub mod session;
mod storage;
mod stretch;
mod voice;

pub use audio::{OUTPUT_RATE, QueueSteering, Resampler};
pub use cartridge::{
    Accessory, AutoPak, AutoPakGame, CARTRIDGE_FIELD_BUDGET, COMPILES_CPU, CartridgeField,
    CartridgeLoadError, CartridgeSession, CartridgeSnapshot, ControllerPak, ExpansionPakUse,
    GUEST_TICKS_PER_SECOND, Halt, LaunchHardware, LaunchPlan, PakActivity, PakStateCheck,
    RestoreError,
};
#[cfg(feature = "rdp")]
pub use draws::{DrawTarget, RdpDraws};
pub use game_card::GameCardOwner;
pub use input::{ButtonLatch, ButtonRepeat, LATCHABLE_BUTTONS, StickTravel, gameplay_input};
pub use pacing::{PaceDecision, Pacer, WorkBudget, pace_for};
pub use pak_space::{PakNote, PakSpace, new_controller_pak, pak_directory};
pub use pinch64_core::{
    CONTROLLER_PAK_BYTES, GameBoyCartridge, GameBoyCartridgeError, GameBoyClock, GameBoyMapper,
};
pub use pinch64_core::{
    CartridgeClock, MOUSE_BUTTONS, MouseInput, PakChange, PakChangeError, Utterance, VoiceOutcomes,
};
pub use pinch64_core::{Sc64AttachError, SdCardImage, SdCardImageError};
#[cfg(feature = "rdp")]
pub use pinch64_rdp::{
    CapabilityFailure, DeviceInfo as RdpDeviceInfo, DeviceProfile, FrontendContext, FrontendDevice,
    FrontendNegotiation, PendingScanout, QueueLock, RdpDevice, RdpError, RenderScale,
    RetainedImage, Scanout, ScanoutImage,
};
pub use ports::{PortPresence, SpecialDevice};
#[cfg(feature = "rdp")]
pub use render::{RenderError, Renderer};
#[cfg(any(target_os = "linux", windows))]
pub use storage::lock_save_target;
pub use storage::{
    SaveHistory, SaveLock, WriteStateError, check_output_paths, create_output_stream,
    create_owned_state, edit_owned_state, output_aliases, previous_save_name, replace_owned_state,
    same_path_name, settle_owned_states, swap_owned_states, write_owned_state, write_state,
};
pub use stretch::{Splicer, TimeStretch};
pub use voice::voice_word_name;

use pinch64_core::{
    AudioBatch, ControllerState, ExecutionExit, Machine, PhysicalAddress, RunReport, SnapshotError,
    TestLoadError, VideoError, VideoFrame, VirtualAddress,
};
use sha2::{Digest, Sha256};
use std::fmt;

/// The M1 direct-test-load convention used by `cases/m1-input-video-audio`: the
/// program is copied to this RDRAM address and entered through KSEG1. This is a
/// diagnostic loader, not cartridge boot.
pub const LOAD_AT: PhysicalAddress = PhysicalAddress(0x0000_1000);
/// Entry PC for [`LOAD_AT`].
pub const ENTRY: VirtualAddress = VirtualAddress(0xFFFF_FFFF_A000_1000);

/// Retirement limit for one `retro_run`. The core stops at the next field
/// boundary well before this; the limit only bounds a request whose boundary
/// never arrives, which is then reported instead of looping forever.
pub const FIELD_BUDGET: u64 = 8_000_000;

/// Nominal guest fields per second, from the core's M1 profile. Adapters use it
/// to describe and pace output; guest fields still end where `run_to_field`
/// reports them.
pub fn field_rate() -> f64 {
    let (clocks_per_second, clocks_per_field) = Machine::m1_nominal_field_rate();
    f64::from(clocks_per_second) / f64::from(clocks_per_field)
}

/// Saved-state envelope: this magic, the SHA-256 of the loaded program, the
/// little-endian `u32` length of the core snapshot, then the snapshot bytes.
/// The core snapshot carries its own format tag and checks its own contents.
const STATE_MAGIC: &[u8; 8] = b"P64HSv1\0";
const STATE_HEADER: usize = STATE_MAGIC.len() + 32 + 4;

/// Why saved state was not restored. The session is unchanged in every case.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StateError {
    /// Not a saved-state envelope, a snapshot longer than the program's
    /// capacity, or non-zero bytes after the snapshot.
    Format,
    /// Saved from a different program than the one loaded.
    OtherProgram,
    /// The core rejected the snapshot.
    Snapshot(SnapshotError),
}

impl fmt::Display for StateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format => {
                formatter.write_str("not a Pinch64 state file, or too long for this program")
            }
            Self::OtherProgram => {
                formatter.write_str("the state was saved from a different program")
            }
            Self::Snapshot(e) => write!(formatter, "the core rejected the snapshot: {e}"),
        }
    }
}

impl std::error::Error for StateError {}

/// How the most recent field request ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FieldOutcome {
    /// The guest reached the next field boundary.
    Field,
    /// The guest stopped for another reason; the session stays halted until reset or restore.
    Halted(ExecutionExit),
}

/// One loaded diagnostic program and its instance-owned machine.
pub struct Session {
    program: Vec<u8>,
    program_id: [u8; 32],
    machine: Machine,
    halted: Option<ExecutionExit>,
    snapshot_capacity: usize,
}

/// Why a program was not loaded into a session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoadError {
    /// The core's direct test loader rejected the program.
    Load(TestLoadError),
    /// The loaded profile does not offer M1 snapshots.
    NoSnapshotProfile,
}

impl fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Load(e) => e.fmt(formatter),
            Self::NoSnapshotProfile => {
                formatter.write_str("the loaded profile has no M1 snapshots")
            }
        }
    }
}

impl std::error::Error for LoadError {}

impl Session {
    pub fn load(program: &[u8]) -> Result<Self, LoadError> {
        let machine = Machine::load_m1_program(LOAD_AT, ENTRY, program).map_err(LoadError::Load)?;
        let snapshot_capacity = machine
            .m1_snapshot_capacity()
            .ok_or(LoadError::NoSnapshotProfile)?;
        Ok(Self {
            program: program.to_vec(),
            program_id: Sha256::digest(program).into(),
            machine,
            halted: None,
            snapshot_capacity,
        })
    }

    /// Direct-load the same program into a fresh machine. The diagnostic has no
    /// cartridge boot, so this is its reset.
    pub fn reset(&mut self) {
        // The program loaded once, so loading it again into a fresh machine cannot fail.
        self.machine = Machine::load_m1_program(LOAD_AT, ENTRY, &self.program)
            .expect("a program that loaded once loads again");
        self.halted = None;
    }

    /// Hold `input` on controller port 1 and run to the next guest field boundary.
    pub fn run_field(&mut self, input: ControllerState) -> FieldOutcome {
        if let Some(exit) = self.halted {
            return FieldOutcome::Halted(exit);
        }
        self.machine.set_controller(input);
        let report = self
            .machine
            .run_to_field(FIELD_BUDGET)
            .expect("an M1 session always has diagnostic devices");
        self.outcome(report)
    }

    fn outcome(&mut self, report: RunReport) -> FieldOutcome {
        match report.exit {
            ExecutionExit::EventDue { .. } => FieldOutcome::Field,
            exit => {
                self.halted = Some(exit);
                FieldOutcome::Halted(exit)
            }
        }
    }

    pub fn video(&self) -> Result<Option<&VideoFrame>, VideoError> {
        self.machine.video_frame()
    }

    pub fn take_audio(&mut self) -> Option<AudioBatch> {
        self.machine.take_audio()
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// Upper bound of [`Self::save_state`]'s length, fixed for the loaded
    /// program, as libretro's fixed-size state requires.
    pub fn state_capacity(&self) -> usize {
        STATE_HEADER + self.snapshot_capacity
    }

    /// The current state in the saved-state envelope, bound to the loaded program.
    pub fn save_state(&self) -> Vec<u8> {
        let snapshot = self
            .machine
            .m1_snapshot_bytes()
            .expect("an M1 session always has diagnostic devices");
        let length = u32::try_from(snapshot.len()).expect("snapshot capacity fits in u32");
        let mut state = Vec::with_capacity(STATE_HEADER + snapshot.len());
        state.extend_from_slice(STATE_MAGIC);
        state.extend_from_slice(&self.program_id);
        state.extend_from_slice(&length.to_le_bytes());
        state.extend_from_slice(&snapshot);
        state
    }

    /// Restore state written by [`Self::save_state`], optionally followed by
    /// zero padding (libretro pads to at least [`Self::state_capacity`]). An
    /// accepted state clears a halt; a rejected one leaves the session
    /// unchanged.
    pub fn restore_state(&mut self, data: &[u8]) -> Result<(), StateError> {
        let envelope = envelope(data)?;
        if envelope.len() > self.state_capacity() {
            return Err(StateError::Format);
        }
        if envelope[STATE_MAGIC.len()..][..32] != self.program_id {
            return Err(StateError::OtherProgram);
        }
        self.machine
            .restore_m1_bytes(&envelope[STATE_HEADER..])
            .map_err(StateError::Snapshot)?;
        self.halted = None;
        Ok(())
    }
}

/// The envelope of saved state, without the zero padding a fixed-size
/// (libretro) state adds after it.
fn envelope(data: &[u8]) -> Result<&[u8], StateError> {
    let rest = data
        .strip_prefix(STATE_MAGIC.as_slice())
        .ok_or(StateError::Format)?;
    let (_program_id, rest) = rest.split_first_chunk::<32>().ok_or(StateError::Format)?;
    let (length, rest) = rest.split_first_chunk::<4>().ok_or(StateError::Format)?;
    let length = usize::try_from(u32::from_le_bytes(*length)).map_err(|_| StateError::Format)?;
    if length > rest.len() || rest[length..].iter().any(|&byte| byte != 0) {
        return Err(StateError::Format);
    }
    Ok(&data[..STATE_HEADER + length])
}

/// Identity of saved state for replay scripts: the SHA-256 of its envelope,
/// so a desktop state file and the same state padded by libretro match.
pub fn state_sha256(data: &[u8]) -> Result<String, StateError> {
    envelope(data).map(sha256_hex)
}

/// Lowercase hexadecimal SHA-256 of `bytes`, the identity replay scripts and
/// traces use for programs and state files.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes).into())
}

/// Fingerprint the four effective controller inputs submitted to each
/// cartridge request. This records host delivery, not guest Joybus polls.
#[derive(Clone, Default)]
pub struct InputDigest(Sha256);

impl InputDigest {
    /// In port order, hash presence followed by the four controller bytes.
    /// A missing controller contributes five zero bytes.
    pub fn record(&mut self, ports: &[Option<ControllerState>; 4]) {
        let mut request = [0; 20];
        for (bytes, port) in request.as_chunks_mut::<5>().0.iter_mut().zip(ports) {
            if let Some(state) = port {
                let [hi, lo] = state.buttons.to_be_bytes();
                *bytes = [1, hi, lo, state.x as u8, state.y as u8];
            }
        }
        self.0.update(request);
    }

    pub fn finish(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

fn hex(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The VIDEO token for a new scanout, before any display scaling.
/// Pixels are XRGB8888 words in row-major order, hashed little-endian.
pub fn trace_video(width: u16, height: u16, pixels: &[u32]) -> String {
    let bytes: Vec<u8> = pixels
        .iter()
        .flat_map(|pixel| pixel.to_le_bytes())
        .collect();
    format!("{width}x{height}:{}", sha256_hex(&bytes))
}

/// One line of a replay trace: what an adapter observed at the end of guest
/// field `field`. Both adapters write this format, so traces compare as text.
///
/// `FIELD DIGEST VIDEO AUDIO`, where `DIGEST` is the core's canonical
/// `state_digest`, `VIDEO` is `WxH:` and the SHA-256 of the XRGB8888 pixels
/// of the field's new scanout (little-endian `u32`, row-major), or `-` when
/// the field produced none (a frontend may still show an earlier frame),
/// and `AUDIO` is `FRAMES:` and the SHA-256 of the guest PCM delivered during
/// the field (interleaved little-endian `i16`, first halfword first), or `-`.
pub fn trace_line(
    field: u64,
    digest: &[u8; 32],
    video: Option<(u16, u16, &[u32])>,
    pcm: &[[i16; 2]],
) -> String {
    let video = video.map_or_else(
        || "-".to_owned(),
        |(width, height, pixels)| trace_video(width, height, pixels),
    );
    let audio = if pcm.is_empty() {
        "-".to_owned()
    } else {
        let bytes: Vec<u8> = pcm
            .as_flattened()
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        format!("{}:{}", pcm.len(), sha256_hex(&bytes))
    };
    format!("{field} {} {video} {audio}", hex(digest))
}

/// Check that `line` is a [`trace_line`] for `field`: the field number,
/// 64 lowercase hexadecimal digits of state digest, then `-` or `WxH:SHA256`
/// for video and `-` or `FRAMES:SHA256` for audio, separated by single spaces.
/// Counts use the writer's decimal spelling. Dimensions fit u16 and a
/// nonempty stereo sample slice supplies the frame count.
pub fn check_trace_line(field: u64, line: &str) -> Result<(), String> {
    // Even the widest decimal counts and all three digests fit.
    if line.len() > 256 {
        return Err("exceeds 256 bytes".to_owned());
    }
    let tokens: Vec<&str> = line.split(' ').take(5).collect();
    let [number, digest, video, audio] = tokens[..] else {
        return Err("expected FIELD DIGEST VIDEO AUDIO".to_owned());
    };
    if number != field.to_string() {
        return Err(format!("expected request {field}, found {number:?}"));
    }
    if !is_sha256(digest) {
        return Err("the state digest is not 64 lowercase hexadecimal digits".to_owned());
    }
    if !(video == "-" || counted(video, true)) {
        return Err("the video column is not - or WxH:SHA256".to_owned());
    }
    if !(audio == "-" || counted(audio, false)) {
        return Err("the audio column is not - or FRAMES:SHA256".to_owned());
    }
    Ok(())
}

/// `FRAMES:SHA256`, or `WxH:SHA256` for video.
fn counted(token: &str, video: bool) -> bool {
    let Some((count, digest)) = token.split_once(':') else {
        return false;
    };
    // Replays compare rows as text. Only accept counts the writer can
    // emit, including its spelling and the dash for an empty audio batch.
    let decimal = |n: &str| n == "0" || n.starts_with(|c| matches!(c, '1'..='9'));
    let dimension = |n: &str| decimal(n) && n.parse::<u16>().is_ok();
    let count_ok = if video {
        count
            .split_once('x')
            .is_some_and(|(width, height)| dimension(width) && dimension(height))
    } else {
        // Each stereo frame takes four bytes. Even on a 64-bit recorder
        // the complete slice must fit in isize::MAX bytes.
        decimal(count)
            && count
                .parse::<u64>()
                .is_ok_and(|frames| (1..=i64::MAX as u64 / 4).contains(&frames))
    };
    count_ok && is_sha256(digest)
}

pub(crate) fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Expand big-endian RGBA5551 pixels to XRGB8888 by bit replication. Alpha is
/// dropped: libretro's XRGB8888 has no alpha channel.
pub fn to_xrgb8888(frame: &VideoFrame, out: &mut Vec<u32>) {
    out.clear();
    out.extend(frame.rgba5551_be.as_chunks::<2>().0.iter().map(|pixel| {
        let value = u16::from_be_bytes(*pixel);
        let expand = |shift: u16| {
            let channel = u32::from((value >> shift) & 0x1f);
            (channel << 3) | (channel >> 2)
        };
        (expand(11) << 16) | (expand(6) << 8) | expand(1)
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_lines_follow_the_trace_format() {
        let digest = "87dbc3d1060a5c16d8dfaf64ff2043d93ecdc05b828d05b96052b4cf96daad99";
        assert!(check_trace_line(0, &format!("0 {digest} - -")).is_ok());
        assert!(check_trace_line(3, &format!("3 {digest} 640x480:{digest} 735:{digest}")).is_ok());
        for bad in [
            format!("1 {digest} - -"),
            format!("0 {digest} -"),
            format!("0 {digest} - - extra"),
            format!("0 {} - -", digest.to_uppercase()),
            format!("0 {digest} 640:{digest} -"),
            format!("0 {digest} - x:{digest}"),
            format!("0 {digest} - 18446744073709551615:{digest}"),
            format!("0 {digest} - +1:{digest}"),
            format!("0 {digest} +1x1:{digest} -"),
            format!("0 {digest}  -"),
        ] {
            assert!(check_trace_line(0, &bad).is_err(), "{bad}");
        }
        // What `trace_line` writes is accepted.
        let line = trace_line(7, &[0xab; 32], Some((1, 1, &[0x00ff_0000])), &[[1, -1]]);
        assert!(check_trace_line(7, &line).is_ok(), "{line}");
    }

    const FIXTURE: &[u8] = include_bytes!("../../../cases/m1-input-video-audio/program.bin");
    /// Samples 1 and 2 of cases/m1-input-video-audio/README.md.
    const SAMPLE_1: ControllerState = ControllerState {
        buttons: 0x8800,
        x: 32,
        y: -16,
    };
    const SAMPLE_2: ControllerState = ControllerState {
        buttons: 0x4021,
        x: 0,
        y: 127,
    };

    /// What an adapter observes after each field.
    fn observe(
        session: &mut Session,
        fields: usize,
    ) -> Vec<([u8; 32], Option<VideoFrame>, Option<AudioBatch>)> {
        (0..fields)
            .map(|_| {
                assert_eq!(session.run_field(SAMPLE_2), FieldOutcome::Field);
                let video = session.video().unwrap().cloned();
                let audio = session.take_audio();
                (session.machine().state_digest(), video, audio)
            })
            .collect()
    }

    #[test]
    fn restored_state_reproduces_the_continuation() {
        let mut session = Session::load(FIXTURE).unwrap();
        assert_eq!(session.run_field(SAMPLE_1), FieldOutcome::Field);
        let saved = session.save_state();
        assert!(saved.len() <= session.state_capacity());
        let first = observe(&mut session, 4);
        assert!(first.iter().any(|(_, video, _)| video.is_some()));
        assert!(first.iter().any(|(_, _, audio)| audio.is_some()));

        session.restore_state(&saved).unwrap();
        assert_eq!(observe(&mut session, 4), first);

        // Zero padding up to the capacity is accepted, as libretro pads.
        let mut padded = saved.clone();
        padded.resize(session.state_capacity(), 0);
        session.restore_state(&padded).unwrap();
        assert_eq!(observe(&mut session, 4), first);
    }

    #[test]
    fn a_fresh_session_restored_from_state_has_its_digest() {
        // Replay traces read the digest of libretro's serialized state this way.
        let mut session = Session::load(FIXTURE).unwrap();
        let mut probe = Session::load(FIXTURE).unwrap();
        for input in [SAMPLE_1, SAMPLE_2, SAMPLE_2, SAMPLE_2] {
            assert_eq!(session.run_field(input), FieldOutcome::Field);
            session.take_audio();
            probe.restore_state(&session.save_state()).unwrap();
            assert_eq!(
                probe.machine().state_digest(),
                session.machine().state_digest()
            );
        }
    }

    #[test]
    fn state_identity_ignores_libretro_padding_but_not_content() {
        let mut session = Session::load(FIXTURE).unwrap();
        let saved = session.save_state();
        let mut padded = saved.clone();
        padded.resize(session.state_capacity(), 0);
        let identity = state_sha256(&saved).unwrap();
        assert_eq!(identity, sha256_hex(&saved));
        assert_eq!(state_sha256(&padded).unwrap(), identity);

        assert_eq!(session.run_field(SAMPLE_1), FieldOutcome::Field);
        assert_ne!(state_sha256(&session.save_state()).unwrap(), identity);
        let mut trailing = padded;
        *trailing.last_mut().unwrap() = 1;
        assert_eq!(state_sha256(&trailing), Err(StateError::Format));
        assert_eq!(state_sha256(b"P64HSv1"), Err(StateError::Format));
    }

    #[test]
    fn trace_lines_name_digest_new_scanout_and_delivered_pcm() {
        let digest = [0xab; 32];
        assert_eq!(
            trace_line(7, &digest, None, &[]),
            format!("7 {} - -", "ab".repeat(32))
        );
        // The hashed bytes: one red XRGB8888 pixel as a little-endian u32, and
        // the halfwords 4096 then 2048 as little-endian i16.
        let line = trace_line(0, &digest, Some((1, 1, &[0x00ff_0000])), &[[4096, 2048]]);
        let fields: Vec<&str> = line.split(' ').collect();
        assert_eq!(
            fields[2],
            format!("1x1:{}", sha256_hex(&[0x00, 0x00, 0xff, 0x00]))
        );
        assert_eq!(
            fields[3],
            format!("1:{}", sha256_hex(&[0x00, 0x10, 0x00, 0x08]))
        );
    }

    #[test]
    fn state_of_another_program_is_rejected_without_change() {
        let saved = Session::load(FIXTURE).unwrap().save_state();
        // The same program with one extra NOP after its end: a different program.
        let other_program = [FIXTURE, &[0; 4]].concat();
        let mut other = Session::load(&other_program).unwrap();
        let before = other.machine().state_digest();
        assert_eq!(other.restore_state(&saved), Err(StateError::OtherProgram));
        assert_eq!(other.machine().state_digest(), before);
    }

    #[test]
    fn damaged_state_is_rejected_without_change() {
        let mut session = Session::load(FIXTURE).unwrap();
        let saved = session.save_state();
        assert_eq!(session.run_field(SAMPLE_1), FieldOutcome::Field);
        let before = session.machine().state_digest();
        let length_at = STATE_MAGIC.len() + 32;
        let mut bad_magic = saved.clone();
        bad_magic[0] ^= 1;
        let mut long_length = saved.clone();
        long_length[length_at..length_at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let mut nonzero_padding = saved.clone();
        nonzero_padding.push(1);
        // A declared snapshot longer than any this program saves, present in full.
        let mut too_long = saved[..STATE_HEADER].to_vec();
        let longest = session.state_capacity() - STATE_HEADER;
        too_long[length_at..length_at + 4]
            .copy_from_slice(&u32::try_from(longest + 1).unwrap().to_le_bytes());
        too_long.resize(STATE_HEADER + longest + 1, 1);
        let mut bad_snapshot = saved.clone();
        bad_snapshot[STATE_HEADER] ^= 1;
        for (damaged, expected) in [
            (&bad_magic, StateError::Format),
            (&saved[..saved.len() - 1].to_vec(), StateError::Format),
            (&long_length, StateError::Format),
            (&nonzero_padding, StateError::Format),
            (&too_long, StateError::Format),
            (
                &bad_snapshot,
                StateError::Snapshot(SnapshotError::Incompatible),
            ),
        ] {
            assert_eq!(session.restore_state(damaged), Err(expected));
            assert_eq!(session.machine().state_digest(), before);
        }
        // Zero padding beyond the capacity is still padding: a frontend may
        // hand over a buffer larger than it was asked for.
        let mut padded = saved.clone();
        padded.resize(session.state_capacity() + 64, 0);
        session.restore_state(&padded).unwrap();
        assert_ne!(session.machine().state_digest(), before);
    }

    fn frame(pixels: &[u16]) -> VideoFrame {
        VideoFrame {
            width: pixels.len() as u16,
            height: 1,
            rgba5551_be: pixels.iter().flat_map(|p| p.to_be_bytes()).collect(),
        }
    }

    #[test]
    fn pixels_expand_by_bit_replication() {
        // Expected values from cases/m1-input-video-audio/README.md.
        let mut out = Vec::new();
        to_xrgb8888(
            &frame(&[0x8801, 0x4021, 0xF801, 0x07C1, 0x003F, 0x0000, 0xFFFF]),
            &mut out,
        );
        assert_eq!(
            out,
            [
                0x8C_00_00, 0x42_00_84, 0xFF_00_00, 0x00_FF_00, 0x00_00_FF, 0, 0xFF_FF_FF
            ]
        );
    }
}

#[cfg(test)]
#[path = "../../pinch64-core/tests/support/reader_cases.rs"]
mod reader_cases;
