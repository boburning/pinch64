// SPDX-License-Identifier: GPL-3.0-or-later

//! Only the solo worker owns a recording. Never hold the UI lock for I/O.
use super::*;
use pinch64_host::{
    Scanout,
    movie::{Cartridge, Movie, Render, SayEvent, Timing, VoiceUnit},
    script::{Pak, Recorder, Start as Boot},
    sha256_hex,
};
use std::{fs, io};

/// One field request emits at most four short controller changes and one
/// fixed-width trace row. Even at 512 bytes per request this fits 9 MiB.
const REQUESTS: usize = 18_000;
const MAX_BYTES: usize = 9 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MovieStatus {
    #[default]
    Off,
    Recording,
    Watching,
    Complete,
    Differs(u32),
    Stopped,
    WrongGame,
    WrongHardware,
    WrongEngine,
    WrongVersion,
    TooLarge,
    Damaged,
    Media,
    Unsupported,
    Renderer,
    Unreadable,
    Saved(u32),
    Limit(u32),
    Empty,
    TransferPak,
    Mouse,
    UnreadSpeech,
    Cheats,
    Wider,
    Boot,
    Storage,
    Full,
    Failed,
}

impl MovieStatus {
    /// Automatic close and game switches must leave a failed write visible.
    pub fn failed(self) -> bool {
        matches!(
            self,
            Self::Full | Self::Storage | Self::Failed | Self::UnreadSpeech
        )
    }
}

impl From<io::Error> for MovieStatus {
    fn from(error: io::Error) -> Self {
        report_error!("movie: {error}");
        if error.kind() == io::ErrorKind::StorageFull {
            Self::Full
        } else {
            Self::Storage
        }
    }
}

pub(super) struct Recording {
    directory: PathBuf,
    number: u32,
    script: Recorder,
    devices: pinch64_host::movie::Devices,
    cartridge: Cartridge,
    render: Render,
    timing: Timing,
    trace: Vec<String>,
    voice: Option<VoiceUnit>,
    unread: bool,
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    // Publish only complete files, never overwrite another recording.
    use pinch64_host::WriteStateError;
    pinch64_host::create_owned_state(path, bytes).map_err(|error| match error {
        WriteStateError::BeforeReplacement(e) | WriteStateError::DirectorySync(e) => e,
    })
}

fn destination(root: &Path) -> io::Result<(PathBuf, u32)> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(root) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && root.symlink_metadata()?.is_dir() => {
        }
        result => result?,
    }
    for number in 1..=9999 {
        let path = root.join(number.to_string());
        match builder.create(&path) {
            Ok(()) => return Ok((path, number)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("all movie folders are in use"))
}

mod playback;
#[cfg(test)]
pub(super) use playback::check_upgrade;
pub(super) use playback::watch;

#[derive(Default)]
pub(super) struct PlaybackOutput {
    #[cfg(test)]
    pub(super) step_gate: Option<(mpsc::Sender<()>, Receiver<()>)>,
    #[cfg(test)]
    pub(super) practice_start: Option<([u8; 32], u8)>,
    #[cfg(test)]
    pub(super) practice_poll: Option<(u8, u8)>,
    #[cfg(test)]
    pub(super) fail_attempt: Option<(mpsc::Sender<()>, Receiver<()>)>,
    pub(super) practice: Option<PracticeInput>,
    pub(super) failed: bool,
    pub(super) matched: u32,
    pub(super) total: u32,
    pub(super) keyboard_fast: bool,
    pub(super) pad_fast: bool,
    pub(super) observed: bool,
    pub(super) fields: u64,
    pub(super) ticks: u64,
    pub(super) pictures: readback::Pictures,
}

impl PlaybackOutput {
    pub(super) fn can_practice(&self) -> bool {
        self.matched > 0 && self.matched < self.total
    }
}

// Keep menu holds and practice inputs out of the ordinary input sampler.
// Require a neutral live sample per device after every transition.
#[derive(Default)]
pub(super) struct PracticeInput {
    keys: u32,
    keys_ready: bool,
    pub(super) mouse_ready: bool,
    pads_ready: [bool; 4],
    ports: Ports,
}

impl PracticeInput {
    pub(super) fn set_keys(&mut self, keys: u32, active: bool) {
        if !active {
            // Focus can change between SDL polls.
            self.keys = 0;
            self.keys_ready = false;
            self.pads_ready = [false; 4];
            release_controls(&mut self.ports);
        } else {
            self.keys_ready |= keys == 0;
            if self.keys_ready {
                self.keys = keys;
            }
        }
    }

    pub(super) fn pads(
        &mut self,
        mut ports: Ports,
        active: bool,
        sticks: StickSettings,
        missing: u32,
    ) {
        for (port, (ready, pad)) in self.pads_ready.iter_mut().zip(&mut ports).enumerate() {
            *ready = active
                && missing & (1 << port) == 0
                && pad.is_some_and(|p| {
                    *ready
                        || sticks.gameplay(port, p, ControllerState::default())
                            == ControllerState::default()
                });
            if !*ready && pad.is_some() {
                *pad = Some(ControllerState::default());
            }
        }
        self.ports = ports;
    }
}

fn trace(
    index: u64,
    session: &CartridgeSession,
    image: Option<&Scanout>,
    audio: &[pinch64_core::AudioBatch],
) -> String {
    let pixels;
    let video = if let Some(frame) = image.filter(|i| i.width != 0) {
        pixels = frame
            .rgba
            .iter()
            .map(|&[r, g, b, _]| u32::from_be_bytes([0, r, g, b]))
            .collect::<Vec<_>>();
        let side = |n| u16::try_from(n).expect("a VI scanout side fits u16");
        Some((side(frame.width), side(frame.height), pixels.as_slice()))
    } else {
        None
    };
    let pcm: Vec<_> = audio
        .iter()
        .flat_map(|b| b.samples.iter().copied())
        .collect();
    pinch64_host::trace_line(index, &session.machine().state_digest(), video, &pcm)
}

impl Recording {
    // A restart retains these exact committed bytes and the live clock.
    // Refuse unsupported hardware and failed copies before losing play.
    pub(super) fn prepare(
        session: &CartridgeSession,
        root: &Path,
        wider: bool,
    ) -> Result<Self, MovieStatus> {
        if session.cheats().is_some() {
            return Err(MovieStatus::Cheats);
        }
        if wider {
            return Err(MovieStatus::Wider);
        }
        if session.has_changed_boot_code() {
            return Err(MovieStatus::Boot);
        }
        let scale = session.render_scale().ok_or(MovieStatus::Boot)?;
        Self::capture(session, root, Render::Scale(scale.factor()))
    }

    pub(super) fn capture(
        session: &CartridgeSession,
        root: &Path,
        render: Render,
    ) -> Result<Self, MovieStatus> {
        let image = session
            .machine()
            .cartridge_image()
            .ok_or(MovieStatus::Boot)?;
        let (directory, number) = destination(root)?;
        let copy = |name: &str, bytes: &[u8]| -> io::Result<String> {
            write_new(&directory.join(name), bytes)?;
            Ok(sha256_hex(bytes))
        };
        let mut paks: [Option<Pak>; 4] = Default::default();
        for (port, slot) in paks.iter_mut().enumerate() {
            *slot = if let Some(bytes) = card_bytes(session, port) {
                Some(Pak::Controller(copy(
                    &format!("port{}.mpk", port + 1),
                    bytes,
                )?))
            } else if let Some(slot) = transfer_pak(session, port) {
                Some(if let Some(cart) = slot {
                    let (pak, bytes) = pinch64_host::game_boy_save::restart(
                        cart,
                        session.machine().observe_cpu().time,
                    );
                    if let Some(bytes) = bytes {
                        write_new(&directory.join(format!("port{}.sav", port + 1)), &bytes)?;
                    }
                    pak
                } else {
                    Pak::EmptyTransfer
                })
            } else {
                motor(session, port).map(|_| Pak::Rumble)
            };
        }
        let [pak, ports @ ..] = paks;
        let start = Boot::Boot {
            console: session.hardware().console,
            expansion_pak: session.hardware().expansion_pak,
            eeprom_mode: session.hardware().eeprom_mode,
            save: session
                .save()
                .map(|bytes| -> io::Result<String> {
                    let file =
                        pinch64_host::save_file::encode(session.hardware().console.save, bytes);
                    write_new(&directory.join("start.sav"), &file)?;
                    Ok(sha256_hex(bytes))
                })
                .transpose()?,
            clock: session.cartridge_clock().map(Box::new),
            pak,
            ports,
        };
        let program: String = image.sha256().iter().map(|b| format!("{b:02x}")).collect();
        Ok(Self {
            directory,
            number,
            devices: pinch64_host::movie::Devices {
                mouse: session.machine().mouse_port().map(|p| p as u8 + 1),
                ..Default::default()
            },
            script: Recorder::new(&program, &start),
            cartridge: Cartridge::of(image),
            render,
            timing: Timing::of(&session.requested_engine().timing_profile()),
            trace: Vec::new(),
            unread: false,
            voice: session.machine().voice_unit_port().map(|port| VoiceUnit {
                port: port as u8 + 1,
                said: Vec::new(),
            }),
        })
    }

    pub(super) fn record(
        &mut self,
        session: &CartridgeSession,
        ports: [Option<ControllerState>; 4],
        image: Option<&Scanout>,
        audio: &[pinch64_core::AudioBatch],
        said: Option<pinch64_host::Utterance>,
    ) -> bool {
        let index = self.trace.len() as u64;
        // Only commit speech with its trace row. A failed readback or halt
        // still leaves the previous requests available to publish.
        if let Some(unit) = &mut self.voice {
            if let Some(utterance) = said {
                unit.said.push(SayEvent {
                    request: index as u32,
                    utterance,
                });
            }
            let outcomes = session.machine().voice_outcomes().unwrap_or_default();
            self.unread = outcomes.delivered as usize != unit.said.len();
            if outcomes.discarded != 0 {
                return true;
            }
        }
        self.script.record(index, ports);
        self.trace.push(trace(index, session, image, audio));
        self.trace.len() == REQUESTS
    }

    pub(super) fn finish(self) -> Result<MovieStatus, MovieStatus> {
        self.publish(write_new)
    }

    fn publish(
        self,
        write: impl FnOnce(&Path, &[u8]) -> io::Result<()>,
    ) -> Result<MovieStatus, MovieStatus> {
        if self.unread {
            return Err(MovieStatus::UnreadSpeech);
        }
        if self.trace.is_empty() {
            return Ok(MovieStatus::Empty);
        }
        let script = self.script.finish(self.trace.len() as u64);
        let movie = Movie::new(
            &pinch64_core::snapshot_schema(),
            self.render,
            self.cartridge,
            &self.timing,
            None,
            &script,
            Default::default(),
            &self.devices,
            self.voice.as_ref(),
            &[],
            Default::default(),
            None,
            &self.trace,
        )
        .map_err(|error| {
            report_error!("movie: {error}");
            MovieStatus::Failed
        })?;
        let text = movie.to_text();
        if text.len() > MAX_BYTES {
            return Err(MovieStatus::Failed);
        }
        write(&self.directory.join("input.movie"), text.as_bytes())?;
        Ok(if self.trace.len() == REQUESTS {
            MovieStatus::Limit(self.number)
        } else {
            MovieStatus::Saved(self.number)
        })
    }
}

impl Active {
    pub(super) fn stop_movie(&mut self, exchange: &Exchange) {
        if let Some(movie) = self.movie.take() {
            let status = movie.finish().unwrap_or_else(|status| status);
            exchange.observation().movie = status;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pinch64_host::{Accessory, GameBoyCartridge};

    #[test]
    fn movie_practice_needs_a_verified_unfinished_prefix() {
        let mut output = PlaybackOutput {
            total: 2,
            ..Default::default()
        };
        assert!(!output.can_practice());
        output.matched = 1;
        assert!(output.can_practice());
        output.matched = 2;
        assert!(!output.can_practice());
    }

    #[test]
    fn movie_practice_needs_a_live_release_on_each_pad() {
        let mut input = PracticeInput::default();
        let down = Some(ControllerState {
            buttons: 0x8000,
            x: 80,
            y: 0,
        });
        let up = Some(ControllerState::default());
        let sample = |input: &mut PracticeInput, ports, active| {
            input.pads(ports, active, StickSettings::default(), 0);
            input.ports
        };
        assert_eq!(sample(&mut input, [down; 4], true), [up; 4]);
        sample(&mut input, [up, down, None, None], true);
        assert_eq!(sample(&mut input, [down; 4], true), [down, up, up, up]);
        input.set_keys(0, false);
        assert_eq!(input.ports, [up; 4]);
        input.pads([up; 4], true, StickSettings::default(), 1);
        assert_eq!(sample(&mut input, [down; 4], true), [up, down, down, down]);
        sample(&mut input, [up; 4], false);
        assert_eq!(sample(&mut input, [down; 4], true), [up; 4]);
    }

    #[test]
    fn unread_speech_never_publishes_an_unverifiable_movie() {
        let temp = tempfile::tempdir().unwrap();
        let mut game =
            CartridgeSession::boot(crate::guest::probe::probe(false, false), None).unwrap();
        assert!(game.attach_voice_unit(3));
        let mut movie = Recording::capture(&game, temp.path(), Render::Off).unwrap();
        movie.record(
            &game,
            [None; 4],
            None,
            &[],
            Some(pinch64_host::Utterance::Unmatched),
        );
        assert_eq!(movie.finish(), Err(MovieStatus::UnreadSpeech));
        assert!(!temp.path().join("1/input.movie").exists());
    }

    #[test]
    fn unsupported_starts_leave_the_session_and_profile_alone() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("movies");
        let mut game =
            CartridgeSession::boot(crate::guest::probe::probe(false, false), None).unwrap();
        let reason = |session: &CartridgeSession, wider| {
            Recording::prepare(session, &root, wider).err().unwrap()
        };
        assert_eq!(reason(&game, true), MovieStatus::Wider);
        game.set_cheats(Some(Cheats::parse("80003004 0001", 4 << 20).unwrap()));
        assert_eq!(reason(&game, false), MovieStatus::Cheats);
        assert!(!root.exists());
    }

    #[test]
    fn a_timer_only_cartridge_copies_the_partial_second_without_mutating_play() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("movies");
        let mut game =
            CartridgeSession::boot(crate::guest::probe::probe(false, false), None).unwrap();
        let mut rom = vec![0; 0x8000];
        rom[0x147] = 0x0f; // MBC3 timer
        let timer = GameBoyCartridge::new(rom.into(), None).unwrap();
        assert!(game.set_extra_accessory(3, Some(Accessory::TransferPak(Some(timer)))));
        game.run_field(ControllerState::default());
        let before = game.machine().state_digest();
        assert!(!root.exists());
        let movie = Recording::capture(&game, &root, Render::Off).unwrap();
        let ticks = game.machine().observe_cpu().time.ticks();
        assert!(ticks > 0);
        assert!(
            movie
                .script
                .finish(1)
                .contains(&format!(" gbclock {ticks}"))
        );
        assert_eq!(fs::metadata(root.join("1/port4.sav")).unwrap().len(), 48);
        assert_eq!(game.machine().state_digest(), before);
    }

    #[test]
    fn the_last_request_fits_with_all_four_ports_changing_every_time() {
        let root = tempfile::tempdir().unwrap();
        let game = CartridgeSession::boot(crate::guest::probe::probe(false, false), None).unwrap();
        let mut movie = Recording::capture(&game, root.path(), Render::Off).unwrap();
        // Populate a full prefix without hashing RDRAM 18,000 times.
        for index in 0..REQUESTS - 1 {
            let pad = ControllerState {
                buttons: 0xffff,
                x: -128,
                y: -128 + (index % 2) as i8,
            };
            movie.script.record(index as u64, [Some(pad); 4]);
            movie.trace.push(format!(
                "{index} {} 640x480:{} 800:{}",
                "a".repeat(64),
                "b".repeat(64),
                "c".repeat(64)
            ));
        }
        assert!(movie.record(&game, [None; 4], None, &[], None));
        assert_eq!(movie.finish(), Ok(MovieStatus::Limit(1)));
        let text = fs::read_to_string(root.path().join("1/input.movie")).unwrap();
        assert!(text.len() < MAX_BYTES);
        assert_eq!(Movie::parse(&text).unwrap().requests() as usize, REQUESTS);
    }

    #[test]
    fn a_full_disk_is_distinct_from_a_completed_or_empty_movie() {
        let root = tempfile::tempdir().unwrap();
        let game = CartridgeSession::boot(crate::guest::probe::probe(false, false), None).unwrap();
        let make = || Recording::capture(&game, root.path(), Render::Off).unwrap();
        assert_eq!(make().finish(), Ok(MovieStatus::Empty));
        let mut movie = make();
        movie.record(&game, [None; 4], None, &[], None);
        assert_eq!(
            movie.publish(|_, _| Err(io::ErrorKind::StorageFull.into())),
            Err(MovieStatus::Full)
        );
        let mut movie = make();
        movie.record(&game, [None; 4], None, &[], None);
        let path = movie.directory.join("input.movie");
        fs::write(&path, b"other").unwrap();
        assert_eq!(movie.finish(), Err(MovieStatus::Storage));
        assert_eq!(fs::read(path).unwrap(), b"other");
    }
}
