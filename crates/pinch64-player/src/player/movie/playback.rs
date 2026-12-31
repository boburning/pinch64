// SPDX-License-Identifier: GPL-3.0-or-later

//! A movie owns no profile, progress, state files or input sampler.
//! The ordinary session stays paused for the whole nested command loop.
use super::*;
use MovieStatus::*;
use pinch64_host::{Accessory, movie::verify::TraceVerifier, script::Script};
use std::io::Read;

fn plain(path: &Path, directory: bool) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    if directory {
        meta.is_dir()
    } else {
        meta.is_file()
    }
}

// Check the opened file before reading even a byte. A hard link to a
// live save looks like a regular file in the recording directory.
#[cfg(windows)]
fn single_link(file: &fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // SAFETY: file owns the handle throughout this synchronous call. On
    // success Windows initialized the entire output structure.
    unsafe {
        GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) != 0
            && info.assume_init().nNumberOfLinks == 1
    }
}

#[cfg(unix)]
fn single_link(file: &fs::File) -> bool {
    use std::os::unix::fs::MetadataExt;
    file.metadata().is_ok_and(|meta| meta.nlink() == 1)
}

fn read(path: PathBuf, limit: usize) -> Result<Vec<u8>, MovieStatus> {
    if !plain(&path, false) {
        return Err(Unreadable);
    }
    let file = fs::File::open(path).map_err(|_| Unreadable)?;
    #[cfg(any(unix, windows))]
    if !single_link(&file) {
        return Err(Unreadable);
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Unreadable)?;
    if bytes.len() > limit {
        return Err(TooLarge);
    }
    Ok(bytes)
}

fn parse(text: &str) -> Result<Movie, MovieStatus> {
    if !text.starts_with("pinch64-movie ") || !text.ends_with('\n') {
        return Err(Damaged);
    }
    use pinch64_host::movie::{HEADER, TRANSFER_HEADER};
    if !matches!(text.lines().next(), Some(HEADER | TRANSFER_HEADER)) {
        return Err(WrongVersion);
    }
    // Bound allocations before the general parser collects owned rows. A
    // desktop recording has at most four changes and one trace per request.
    let mut rows = None;
    for (index, line) in text.lines().enumerate() {
        if index >= REQUESTS * 5 + 10 || line.len() > 1024 {
            return Err(TooLarge);
        }
        if let Some(count) = &mut rows {
            *count += 1;
            if *count > REQUESTS {
                return Err(TooLarge);
            }
        } else if line == "trace" {
            rows = Some(0);
        }
    }
    let movie = Movie::parse(text).map_err(|_| Damaged)?;
    let schema: String = pinch64_core::snapshot_schema()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if movie.core() != schema {
        return Err(WrongVersion);
    }
    if movie.devices().mouse.is_some() {
        return Err(Mouse);
    }
    if movie.drive().is_some()
        || movie.devices() != &Default::default()
        || !movie.paks().is_empty()
        || movie.cheats().is_some()
        || movie.halt().is_some()
    {
        return Err(Unsupported);
    }
    Ok(movie)
}

impl Player {
    /// Numbered desktop recordings, highest folder number first. Recheck
    /// everything at open, including files replaced since selection.
    pub fn movie_numbers(profile: &Path) -> Vec<u32> {
        let root = profile.join("movies");
        if !plain(&root, true) {
            return Vec::new();
        }
        let mut numbers = Vec::new();
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.take(10_000).flatten() {
                let name = entry.file_name();
                if let Some(number @ 1..=9999) = name.to_str().and_then(|s| s.parse::<u32>().ok())
                    && name == std::ffi::OsStr::new(&number.to_string())
                    && plain(&entry.path(), true)
                    && entry.path().join("input.movie").symlink_metadata().is_ok()
                {
                    numbers.push(number);
                }
            }
        }
        numbers.sort_unstable_by(|a, b| b.cmp(a));
        numbers
    }
}

struct Playback {
    session: CartridgeSession,
    script: Script,
    verifier: TraceVerifier,
    spoken: u32,
    said: std::iter::Peekable<std::vec::IntoIter<SayEvent>>,
    mixer: Mixer,
}

impl Playback {
    fn open(game: &CartridgeSession, root: &Path, number: u32) -> Result<Self, MovieStatus> {
        let dir = root.join(number.to_string());
        if !plain(root, true) || !plain(&dir, true) {
            return Err(Unreadable);
        }
        if game.machine().mouse_port().is_some() {
            return Err(Mouse);
        }
        let bytes = read(dir.join("input.movie"), MAX_BYTES)?;
        let movie = parse(std::str::from_utf8(&bytes).map_err(|_| Damaged)?)?;
        let image = game.machine().cartridge_image().ok_or(WrongGame)?;
        let board = movie.cartridge();
        let timing = Timing::of(&game.requested_engine().timing_profile());
        if movie.timing() != &timing {
            return Err(WrongEngine);
        }
        let scale = game.render_scale().ok_or(MovieStatus::Renderer)?;
        if movie.render() != Render::Scale(scale.factor()) {
            return Err(WrongHardware);
        }
        let (script, voice, _, lines) = movie.into_parts();
        let port = voice.as_ref().map(|unit| usize::from(unit.port - 1));
        if port != game.machine().voice_unit_port() {
            return Err(WrongHardware);
        }
        let id: String = image.sha256().iter().map(|b| format!("{b:02x}")).collect();
        if script.program() != Some(id.as_str()) {
            return Err(WrongGame);
        }
        let Some(super::Boot::Boot {
            expansion_pak,
            eeprom_mode,
            save,
            clock,
            pak,
            ports,
        }) = script.start()
        else {
            return Err(Damaged);
        };
        let hardware = game.hardware();
        if board != Cartridge::of(image)
            || *expansion_pak != hardware.expansion_pak
            || *eeprom_mode != hardware.eeprom_mode
            || clock.is_some() != board.clock
        {
            return Err(WrongHardware);
        }

        let media = |name: &str, len: usize, digest: &str| {
            let bytes = read(dir.join(name), len).map_err(|_| Media)?;
            if bytes.len() != len || sha256_hex(&bytes) != digest {
                return Err(Media);
            }
            Ok(bytes.into_boxed_slice())
        };
        let save = match (image.save_capacity(), save) {
            (Some(len), Some(hash)) => Some(media("start.sav", len, hash)?),
            (None, None) => None,
            _ => return Err(Media),
        };
        let installed = PakChoice::installed(game);
        let mut accessories: [Option<Accessory>; 4] = Default::default();
        for (port, slot) in std::iter::once(pak).chain(ports).enumerate() {
            accessories[port] = match (slot, installed[port]) {
                (Some(Pak::Controller(hash)), PakChoice::Controller) => {
                    let bytes = media(
                        &format!("port{}.mpk", port + 1),
                        pinch64_core::CONTROLLER_PAK_BYTES,
                        hash,
                    )?;
                    Some(Accessory::ControllerPak(
                        bytes.try_into().map_err(|_| Media)?,
                    ))
                }
                (Some(Pak::EmptyTransfer), PakChoice::Transfer)
                    if transfer_pak(game, port) == Some(None) =>
                {
                    Some(Accessory::TransferPak(None))
                }
                (
                    Some(pak @ (Pak::Transfer { .. } | Pak::TransferRestart { .. })),
                    PakChoice::Transfer,
                ) => {
                    use pinch64_host::game_boy_save::{MAX_SAVE_BYTES, mount_recorded};
                    let cart = transfer_pak(game, port).flatten().ok_or(TransferPak)?;
                    let bytes = if matches!(pak, Pak::Transfer { save: None, .. }) {
                        None
                    } else {
                        Some(
                            read(dir.join(format!("port{}.sav", port + 1)), MAX_SAVE_BYTES)
                                .map_err(|e| if e == TooLarge { TooLarge } else { TransferPak })?,
                        )
                    };
                    let cart = mount_recorded(cart.rom(), bytes.as_deref(), pak)
                        .map_err(|_| TransferPak)?;
                    Some(Accessory::TransferPak(Some(cart)))
                }
                (
                    Some(Pak::EmptyTransfer | Pak::Transfer { .. } | Pak::TransferRestart { .. }),
                    _,
                ) => return Err(TransferPak),
                (Some(Pak::Rumble), PakChoice::Rumble) => Some(Accessory::RumblePak),
                (None, PakChoice::NoPak | PakChoice::Voice) => None,
                _ => return Err(WrongHardware),
            };
        }
        // Reuse only the mounted, normalized image. Never reopen a game path.
        let image = CartridgeImage::from_bytes(image.bytes().to_vec()).map_err(|_| WrongGame)?;
        let mut session =
            CartridgeSession::boot_image(image, save, hardware, accessories[0].take())
                .map_err(|_| WrongHardware)?;
        for (port, accessory) in accessories.into_iter().enumerate().skip(1) {
            if accessory.is_some() && !session.set_extra_accessory(port, accessory) {
                return Err(WrongHardware);
            }
        }
        if let Some(clock) = clock
            && !session.set_cartridge_clock(**clock)
        {
            return Err(Media);
        }
        if let Some(port) = port
            && !session.attach_voice_unit(port)
        {
            return Err(WrongHardware);
        }
        session.set_engine(game.requested_engine());
        let renderer =
            pinch64_host::Renderer::scaled(RdpDevice::Own, hardware.expansion_pak, scale)
                .map_err(|_| MovieStatus::Renderer)?;
        session.set_pending_pictures(true);
        session.prepare_pipelines();
        if !session.attach_renderer(renderer) {
            return Err(MovieStatus::Renderer);
        }
        Ok(Self {
            session,
            script,
            verifier: TraceVerifier::new(lines),
            spoken: 0,
            said: voice
                .map(|unit| unit.said)
                .unwrap_or_default()
                .into_iter()
                .peekable(),
            mixer: Mixer::movie(),
        })
    }

    fn step(&mut self, exchange: &Exchange, pacer: &mut Pacer) -> Result<Instant, MovieStatus> {
        let index = self.verifier.matched();
        let before = self.session.machine().observe_cpu().time.ticks();
        let ports = self.script.ports_at(u64::from(index));
        if let Some(port) = self.session.machine().voice_unit_port()
            && ports[port].is_some()
        {
            return Err(Damaged);
        }
        if let Some(event) = self.said.next_if(|event| event.request == index) {
            if !self.session.say(event.utterance) {
                return Err(Differs(index));
            }
            self.spoken += 1;
        }
        let outcome = self.session.run_field_with_ports(ports);
        self.session.finish_drawing();
        if let Some(halt) = self.session.halted() {
            return Err(match halt {
                pinch64_host::Halt::Render(_) => MovieStatus::Renderer,
                _ => Differs(index),
            });
        }
        let audio = self.session.take_audio();
        let frame = if outcome == CartridgeField::Field {
            self.session
                .take_pending_frame()
                .map(PendingScanout::finish)
                .transpose()
                .map_err(|_| MovieStatus::Renderer)?
        } else {
            None
        };
        let actual = trace(u64::from(index), &self.session, frame.as_ref(), &audio);
        if self.verifier.check(&actual, false) {
            return Err(Differs(index));
        }
        if let Some(outcomes) = self.session.machine().voice_outcomes()
            && (outcomes.discarded != 0
                || (self.verifier.complete() && outcomes.delivered != self.spoken))
        {
            return Err(Differs(index));
        }
        self.mixer.deliver(&exchange.audio, &audio);
        let ticks = self.session.machine().observe_cpu().time.ticks();
        let mut output = exchange.observation();
        let movie = output.playback.as_mut().expect("watching");
        movie.ticks = ticks;
        if outcome == CartridgeField::Field {
            movie.fields += 1;
            if let Some(frame) = frame {
                movie.pictures.publish(movie.fields, frame, false);
            } else {
                movie.pictures.clear();
            }
        }
        drop(output);
        let now = Instant::now();
        let period = pace_for(ticks - before);
        let mut delay = pacer.advance_at(period, now).delay;
        if self.verifier.complete() {
            // Even a late final request needs one display period. Allow
            // already queued PCM to play without waiting on device events.
            let queued = exchange.audio.snapshot().queued_frames;
            let tail =
                Duration::from_secs_f64(queued as f64 / f64::from(pinch64_host::OUTPUT_RATE));
            delay = delay.max(period).max(tail);
        }
        Ok(now + delay)
    }
}

pub(in crate::player) fn watch(
    game: &CartridgeSession,
    root: &Path,
    number: u32,
    exchange: &Exchange,
    requests: &Receiver<Action>,
    wake: &Wake,
) {
    let mut movie = match Playback::open(game, root, number) {
        Ok(movie) => movie,
        Err(reason) => {
            let mut output = exchange.observation();
            output.movie = reason;
            output.pending = Pending::None;
            return;
        }
    };
    {
        let mut output = exchange.observation();
        output.playback = Some(PlaybackOutput {
            observed: false,
            fields: 0,
            ticks: 0,
            pictures: readback::Pictures::cleared(),
        });
        output.movie = Watching;
        output.phase = Phase::Playing;
        output.pending = Pending::None;
    }
    wake();
    let mut paused = false;
    let mut pacer = Pacer::new(60.);
    let mut deadline = Instant::now();
    let mut finished = None;
    loop {
        let action = if paused {
            requests
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        } else {
            requests.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        };
        match action {
            Ok(Action::Pause) => {
                paused = true;
                movie.mixer.clear(&exchange.audio);
            }
            Ok(Action::Resume) => {
                paused = false;
                pacer = Pacer::new(60.);
                deadline = Instant::now();
            }
            Ok(Action::StopMovie) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                finished.get_or_insert(Stopped);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if movie.verifier.complete() {
                    finished = Some(Complete);
                } else {
                    match movie.step(exchange, &mut pacer) {
                        Ok(next) => {
                            deadline = next;
                            wake();
                            continue;
                        }
                        Err(reason) => finished = Some(reason),
                    }
                }
            }
            _ => continue,
        }
        let mut output = exchange.observation();
        if let Some(result) = finished {
            // A pause/stop can race the last step. Consume its reservation
            // before returning control to the ordinary game.
            if output.pending != Pending::None
                && matches!(action, Err(mpsc::RecvTimeoutError::Timeout))
            {
                continue;
            }
            movie.mixer.clear(&exchange.audio);
            // A short movie can finish before the first UI observation.
            // In that case the paused picture is still on screen.
            if output.playback.take().is_some_and(|movie| movie.observed) {
                output.timeline += 2;
            }
            output.movie = result;
            output.phase = Phase::Paused;
            output.pending = Pending::None;
            return;
        }
        output.phase = if paused {
            Phase::Paused
        } else {
            Phase::Playing
        };
        output.pending = Pending::None;
        drop(output);
        wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_files_and_only_numbered_recordings() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("movies");
        for name in ["1", "9", "10", "0005", "9999", "0", "10000", "bad"] {
            let dir = root.join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("input.movie"), b"test").unwrap();
        }
        assert_eq!(Player::movie_numbers(temp.path()), [9999, 10, 9, 1]);
        let path = root.join("1/input.movie");
        assert_eq!(read(path.clone(), 4).unwrap(), b"test");
        assert_eq!(read(path, 3), Err(TooLarge));
        let rows = format!("pinch64-movie 2\ntrace\n{}", "\n".repeat(REQUESTS + 1));
        assert_eq!(parse(&rows).err(), Some(TooLarge));
        assert_eq!(parse("pinch64-movie 2\n").err(), Some(Damaged));
    }

    #[cfg(unix)]
    #[test]
    fn reject_links_to_ordinary_media() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("progress");
        let movie = temp.path().join("start.sav");
        fs::write(&original, [1]).unwrap();
        std::os::unix::fs::symlink(&original, &movie).unwrap();
        assert_eq!(read(movie, 1), Err(Unreadable));
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn reject_hard_links_to_ordinary_media() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("progress");
        fs::write(&original, [1]).unwrap();
        let card = temp.path().join("port1.mpk");
        fs::hard_link(original, &card).unwrap();
        assert_eq!(read(card, 1), Err(Unreadable));
    }
}
