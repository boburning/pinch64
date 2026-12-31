// SPDX-License-Identifier: GPL-3.0-or-later

//! A movie owns no profile, progress or state files.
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

fn parse(text: &str, timing: &Timing) -> Result<Movie, MovieStatus> {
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
    // A timing change also changes the core fingerprint. Report the
    // engine requirement first, while still requiring an exact core.
    if movie.timing() != timing {
        return Err(WrongEngine);
    }
    let schema: String = pinch64_core::snapshot_schema()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if movie.core() != schema {
        return Err(WrongVersion);
    }
    if movie.drive().is_some()
        || !movie.devices().bio_sensors.is_empty()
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
    last_frame: Option<Scanout>,
    fields: u64,
    verifier: TraceVerifier,
    spoken: u32,
    said: std::iter::Peekable<std::vec::IntoIter<SayEvent>>,
    mixer: Mixer,
}

impl Playback {
    fn open(
        game: &CartridgeSession,
        root: &Path,
        number: u32,
        auto: Option<(usize, PakChoice)>,
    ) -> Result<Self, MovieStatus> {
        let dir = root.join(number.to_string());
        if !plain(root, true) || !plain(&dir, true) {
            return Err(Unreadable);
        }
        let bytes = read(dir.join("input.movie"), MAX_BYTES)?;
        let timing = Timing::of(&game.requested_engine().timing_profile());
        let movie = parse(std::str::from_utf8(&bytes).map_err(|_| Damaged)?, &timing)?;
        let image = game.machine().cartridge_image().ok_or(WrongGame)?;
        let board = movie.cartridge();
        let render = match game.render_scale() {
            Some(scale) => Render::Scale(scale.factor()),
            None if cfg!(test) => Render::Off,
            _ => return Err(MovieStatus::Renderer),
        };
        if movie.render() != render {
            return Err(WrongHardware);
        }
        let mouse = movie.devices().mouse.map(|p| usize::from(p - 1));
        let (script, voice, _, lines) = movie.into_parts();
        let port = voice.as_ref().map(|unit| usize::from(unit.port - 1));
        let mut installed = PakChoice::installed(game);
        // Only the Auto slot can follow the recording in either direction.
        // A loaded cartridge always requires the ordinary media checks.
        let mut automatic_transfer = None;
        if let Some((p, choice)) = auto
            && (installed[p] == choice || installed[p] == PakChoice::NoPak)
            && transfer_pak(game, p).flatten().is_none()
        {
            match choice {
                PakChoice::Mouse | PakChoice::Voice => {
                    let recorded = if choice == PakChoice::Mouse {
                        mouse
                    } else {
                        port
                    };
                    installed[p] = if recorded == Some(p) {
                        choice
                    } else {
                        PakChoice::NoPak
                    };
                }
                PakChoice::Transfer => automatic_transfer = Some(p),
                _ => {}
            }
        }
        if mouse != installed.iter().position(|d| *d == PakChoice::Mouse) {
            return Err(Mouse);
        }
        if port != installed.iter().position(|d| *d == PakChoice::Voice) {
            return Err(WrongHardware);
        }
        let id: String = image.sha256().iter().map(|b| format!("{b:02x}")).collect();
        if script.program() != Some(id.as_str()) {
            return Err(WrongGame);
        }
        let Some(super::Boot::Boot {
            console,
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
            || *console != hardware.console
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
            (Some(len), Some(hash)) => {
                use pinch64_host::save_file;
                let chip = hardware.console.save;
                let file = read(dir.join("start.sav"), len + save_file::overhead(chip))
                    .map_err(|_| Media)?;
                let bytes = save_file::decode(chip, &file).ok_or(Media)?;
                if bytes.len() != len || sha256_hex(bytes) != *hash {
                    return Err(Media);
                }
                Some(Box::<[u8]>::from(bytes))
            }
            (None, None) => None,
            _ => return Err(Media),
        };
        let mut accessories: [Option<Accessory>; 4] = Default::default();
        for (port, slot) in std::iter::once(pak).chain(ports).enumerate() {
            accessories[port] = match (slot, installed[port]) {
                (None, _) if automatic_transfer == Some(port) => None,
                (Some(Pak::EmptyTransfer), _) if automatic_transfer == Some(port) => {
                    Some(Accessory::TransferPak(None))
                }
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
                (None, PakChoice::NoPak | PakChoice::Voice | PakChoice::Mouse) => None,
                _ => return Err(WrongHardware),
            };
        }
        let session = Self::disposable(
            game,
            save,
            accessories,
            clock.as_deref().copied(),
            port,
            mouse,
        )?;
        Ok(Self {
            session,
            script,
            last_frame: None,
            fields: 0,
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

    fn disposable(
        game: &CartridgeSession,
        save: Option<Box<[u8]>>,
        mut accessories: [Option<Accessory>; 4],
        clock: Option<pinch64_core::CartridgeClock>,
        port: Option<usize>,
        mouse: Option<usize>,
    ) -> Result<CartridgeSession, MovieStatus> {
        let image = game.machine().cartridge_image().ok_or(WrongGame)?;
        let hardware = game.hardware();

        // Reuse only the mounted, normalized image. Never reopen a game path.
        let mut image =
            CartridgeImage::from_bytes(image.bytes().to_vec()).map_err(|_| WrongGame)?;
        image.set_console(hardware.console);
        let mut session =
            CartridgeSession::boot_image(image, save, hardware, accessories[0].take())
                .map_err(|_| WrongHardware)?;
        for (port, accessory) in accessories.into_iter().enumerate().skip(1) {
            if accessory.is_some() && !session.set_extra_accessory(port, accessory) {
                return Err(WrongHardware);
            }
        }
        if let Some(clock) = clock
            && !session.set_cartridge_clock(clock)
        {
            return Err(Media);
        }
        if let Some(port) = port
            && !session.attach_voice_unit(port)
        {
            return Err(WrongHardware);
        }
        if let Some(port) = mouse
            && !session.attach_mouse(port)
        {
            return Err(Mouse);
        }
        session.set_engine(game.requested_engine());
        let Some(scale) = game.render_scale() else {
            return if cfg!(test) {
                Ok(session)
            } else {
                Err(MovieStatus::Renderer)
            };
        };
        let renderer =
            pinch64_host::Renderer::scaled(RdpDevice::Own, hardware.expansion_pak, scale)
                .map_err(|_| MovieStatus::Renderer)?;
        session.set_pending_pictures(true);
        session.prepare_pipelines();
        if !session.attach_renderer(renderer) {
            return Err(MovieStatus::Renderer);
        }
        Ok(session)
    }

    // Fork only from the already validated in-memory movie. Never reopen
    // even the movie folder, which may have changed since playback began.
    fn fork(&mut self) -> Option<CartridgeSession> {
        let source = &mut self.session;
        let snapshot = source.snapshot()?;
        let mut accessories: [Option<Accessory>; 4] = Default::default();
        for (port, pak) in PakChoice::installed(source).into_iter().enumerate() {
            accessories[port] = match pak {
                PakChoice::Controller | PakChoice::GameCard => Some(Accessory::ControllerPak(
                    Box::new(*card_bytes(source, port)?),
                )),
                PakChoice::Rumble => Some(Accessory::RumblePak),
                PakChoice::Transfer => {
                    Some(Accessory::TransferPak(transfer_pak(source, port)?.cloned()))
                }
                PakChoice::Voice | PakChoice::NoPak | PakChoice::Mouse => None,
            };
        }
        let mut session = Self::disposable(
            source,
            source.save().map(Into::into),
            accessories,
            source.cartridge_clock(),
            source.machine().voice_unit_port(),
            source.machine().mouse_port(),
        )
        .ok()?;
        session.restore_owned(snapshot).ok()?;
        // Check the restored guest against the verified machine before
        // admitting even the first live input.
        (session.machine().state_digest() == source.machine().state_digest()).then_some(session)
    }

    fn show_moment(&self, m: &mut PlaybackOutput) {
        m.fields = self.fields;
        m.ticks = self.session.machine().observe_cpu().time.ticks();
        if let Some(frame) = self.last_frame.clone() {
            m.pictures.publish(m.fields, frame, false);
        } else {
            m.pictures.clear();
        }
    }

    fn step(
        &mut self,
        exchange: &Exchange,
        clock: &mut Clock,
        stepping: bool,
    ) -> Result<Instant, MovieStatus> {
        let index = self.verifier.matched();
        let before = self.session.machine().observe_cpu().time.ticks();
        let mut ports = self.script.ports_at(u64::from(index));
        if let Some(port) = self.session.machine().mouse_port() {
            let sample = ports[port].take().unwrap_or_default();
            if !self.session.move_mouse(pinch64_host::MouseInput {
                buttons: sample.buttons & pinch64_host::MOUSE_BUTTONS,
                x: sample.x.into(),
                y: sample.y.into(),
            }) && sample != ControllerState::default()
            {
                return Err(Differs(index));
            }
        }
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
        #[cfg(test)]
        if stepping {
            // Let the service test send Stop during a real request, without
            // holding the observation lock or relying on scheduling luck.
            let gate = exchange
                .observation()
                .playback
                .as_mut()
                .unwrap()
                .step_gate
                .take();
            if let Some((started, resume)) = gate {
                started.send(()).unwrap();
                resume.recv_timeout(Duration::from_secs(60)).unwrap();
            }
        }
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
        // Only host delivery changes. Even silent steps verify all guest PCM.
        if !stepping && clock.fast.is_none() {
            self.mixer.deliver(&exchange.audio, &audio);
        }
        let ticks = self.session.machine().observe_cpu().time.ticks();
        let mut output = exchange.observation();
        let movie = output.playback.as_mut().expect("watching");
        movie.matched = self.verifier.matched();
        movie.ticks = ticks;
        if outcome == CartridgeField::Field {
            self.last_frame = frame.clone();
            self.fields += 1;
            movie.fields = self.fields;
            if let Some(frame) = frame {
                movie.pictures.publish(movie.fields, frame, false);
            } else {
                movie.pictures.clear();
            }
        }
        let now = Instant::now();
        if let Some(hold) = &mut output.hold {
            hold.steps += 1;
            hold.blank = outcome != CartridgeField::Field;
            hold.fields += u64::from(!hold.blank);
        }
        if let Some(run) = &mut clock.fast
            && let Some(speed) = run.observe(now, ticks)
        {
            output.fast_forward = Some(FastForward { speed: Some(speed) });
        }
        drop(output);
        let period = pace_for(ticks - before);
        let mut delay = if stepping {
            Duration::ZERO
        } else {
            clock.delay(period, now)
        };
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

// Attempts publish pictures only. Drain guest audio without sending it
// to the live device. No ordinary worker, recorder or rewind queue runs.
fn practice_step(
    session: &mut CartridgeSession,
    exchange: &Exchange,
    clock: &mut Clock,
) -> Option<Instant> {
    let mut ports = {
        let output = exchange.observation();
        let input = output.playback.as_ref()?.practice.as_ref()?;
        InputSample {
            keyboard: Player::keyboard(input.keys, true),
            gamepads: input.ports,
            sticks: exchange.input.lock().unwrap().sticks,
            ..Default::default()
        }
        .gameplay(output.active_presence)
    };
    if let Some(port) = session.machine().voice_unit_port() {
        ports[port] = None;
    }
    let before = session.machine().observe_cpu().time.ticks();
    exchange.apply_mouse(session, &mut ports, false);
    let result = session.run_field_with_ports(ports);
    session.finish_drawing();
    if session.halted().is_some() {
        return None;
    }
    session.take_audio();
    let frame = if result == CartridgeField::Field {
        session
            .take_pending_frame()
            .map(PendingScanout::finish)
            .transpose()
            .ok()?
    } else {
        None
    };
    let ticks = session.machine().observe_cpu().time.ticks();
    let mut output = exchange.observation();
    let m = output.playback.as_mut()?;
    #[cfg(test)]
    {
        m.practice_poll = session
            .machine()
            .last_cartridge_poll(0)
            .map(|(_, bytes)| (bytes[0], session.save().map_or(0, |s| s[3])));
        if let Some((started, resume)) = m.fail_attempt.take() {
            drop(output);
            started.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(60)).unwrap();
            return None;
        }
    }
    m.ticks = ticks;
    if result == CartridgeField::Field {
        m.fields += 1;
        if let Some(frame) = frame {
            m.pictures.publish(m.fields, frame, false);
        } else {
            m.pictures.clear();
        }
    }
    let now = Instant::now();
    Some(now + clock.delay(pace_for(ticks - before), now))
}

// A speed change starts a fresh host schedule. No guest state lives here.
struct Clock {
    pacer: Pacer,
    fast: Option<FastRun>,
    limit: u32,
}

impl Clock {
    fn normal() -> Self {
        Self {
            pacer: Pacer::new(60.),
            fast: None,
            limit: 100,
        }
    }

    fn delay(&mut self, period: Duration, now: Instant) -> Duration {
        if self.limit == 0 {
            return Duration::ZERO;
        }
        self.pacer.advance_at(period * 100 / self.limit, now).delay
    }

    fn follow_speed(&mut self, exchange: &Exchange, mixer: &mut Mixer) {
        let mut output = exchange.observation();
        let movie = output.playback.as_ref().expect("watching");
        let fast = movie.keyboard_fast || movie.pad_fast;
        if fast == self.fast.is_some() {
            return;
        }
        *self = Self::normal();
        if fast {
            self.fast = Some(FastRun::new(Instant::now(), movie.ticks));
            self.limit = u32::from(exchange.speed.lock().unwrap().fast_limit);
        }
        output.fast_forward = fast.then(FastForward::default);
        drop(output);
        mixer.clear(&exchange.audio);
    }
}

pub(in crate::player) fn watch(
    game: &CartridgeSession,
    root: &Path,
    number: u32,
    auto: Option<(usize, PakChoice)>,
    exchange: &Exchange,
    requests: &Receiver<Action>,
    wake: &Wake,
) {
    let mut movie = match Playback::open(game, root, number, auto) {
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
        *exchange.mouse.lock().unwrap() = Default::default();
        output.publish_ports(&movie.session, auto);
        output.playback = Some(PlaybackOutput {
            total: movie.verifier.requests() as u32,
            pictures: readback::Pictures::cleared(),
            ..Default::default()
        });
        output.movie = Watching;
        output.phase = Phase::Playing;
        output.pending = Pending::None;
    }
    wake();
    let mut attempt = None;
    let mut paused = false;
    let mut holding = false;
    let mut clock = Clock::normal();
    let mut deadline = Instant::now();
    loop {
        let action = if paused || (holding && !movie.verifier.complete()) {
            requests
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        } else {
            requests.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        };
        let finished = match action {
            Ok(Action::StopMovie) | Err(mpsc::RecvTimeoutError::Disconnected) => Some(Stopped),
            _ if movie.verifier.complete() => Some(Complete),
            Ok(Action::Practice | Action::ReturnToMovie) => {
                // Retire the last attempt before allocating another. The
                // verifier, remaining speech and movie renderer never move.
                drop(attempt.take());
                let practice = matches!(action, Ok(Action::Practice));
                if practice {
                    attempt = movie.fork();
                }
                paused = practice && attempt.is_none();
                clock = Clock::normal();
                deadline = Instant::now();
                let mut output = exchange.observation();
                *exchange.mouse.lock().unwrap() = Default::default();
                output.timeline += 1;
                let m = output.playback.as_mut().unwrap();
                m.practice = attempt.as_ref().map(|_| PracticeInput::default());
                m.failed = paused;
                m.keyboard_fast = false;
                m.pad_fast = false;
                movie.show_moment(m);
                #[cfg(test)]
                {
                    m.practice_start = attempt.as_ref().map(|s| {
                        (
                            s.machine().state_digest(),
                            s.save().map_or(0, |bytes| bytes[3]),
                        )
                    });
                    m.practice_poll = None;
                }
                output.phase = if paused {
                    Phase::Paused
                } else {
                    Phase::Playing
                };
                output.pending = Pending::None;
                None
            }
            Ok(Action::Pause | Action::Resume) => {
                paused = matches!(action, Ok(Action::Pause));
                holding = false;
                clock = Clock::normal();
                deadline = Instant::now();
                movie.mixer.clear(&exchange.audio);
                let mut output = exchange.observation();
                let m = output.playback.as_mut().unwrap();
                // A pause queued during the failing field must not erase
                // the failure or turn focus recovery into a movie resume.
                if !paused {
                    m.failed = false;
                }
                if let Some(input) = &mut m.practice {
                    // Pause may arrive before capture publishes its last
                    // delta. Resume always needs a fresh button release.
                    exchange.mouse.lock().unwrap().buttons = 0;
                    *input = PracticeInput {
                        mouse_ready: paused && input.mouse_ready,
                        ..Default::default()
                    };
                }
                output.phase = if paused {
                    Phase::Paused
                } else {
                    Phase::Playing
                };
                output.hold = None;
                output.fast_forward = None;
                output.pending = Pending::None;
                None
            }
            // Pause and Stop reserve the session when sent. Like ordinary
            // play, discard queued steps behind the one already in flight.
            Ok(Action::Advance) if exchange.observation().pending != Pending::None => continue,
            Err(mpsc::RecvTimeoutError::Timeout) if attempt.is_some() => {
                if let Some(next) = practice_step(attempt.as_mut().unwrap(), exchange, &mut clock) {
                    deadline = next;
                } else {
                    drop(attempt.take());
                    paused = true;
                    let mut output = exchange.observation();
                    let m = output.playback.as_mut().unwrap();
                    movie.show_moment(m);
                    m.practice = None;
                    *exchange.mouse.lock().unwrap() = Default::default();
                    m.failed = true;
                    m.keyboard_fast = false;
                    m.pad_fast = false;
                    output.timeline += 1;
                    output.phase = Phase::Paused;
                }
                None
            }
            Ok(Action::Advance) if !holding => {
                holding = true;
                clock = Clock::normal();
                movie.mixer.clear(&exchange.audio);
                let mut output = exchange.observation();
                output.fast_forward = None;
                output.hold = Some(Hold::default());
                None
            }
            Ok(Action::Advance) | Err(mpsc::RecvTimeoutError::Timeout) => {
                if !holding {
                    clock.follow_speed(exchange, &mut movie.mixer);
                }
                match movie.step(exchange, &mut clock, holding) {
                    Ok(next) => {
                        deadline = next;
                        None
                    }
                    Err(reason) => Some(reason),
                }
            }
            _ => continue,
        };
        if let Some(result) = finished {
            let mut output = exchange.observation();
            // Player::request holds this same lock through send. Retire any
            // queued movie steps and a racing pause/stop before exposing the
            // suspended session. Never let them enter its command loop.
            while requests.try_recv().is_ok() {}
            output.hold = None;
            output.fast_forward = None;
            movie.mixer.clear(&exchange.audio);
            // A short movie can finish before the first UI observation.
            // In that case the paused picture is still on screen.
            if output.playback.take().is_some_and(|movie| movie.observed) {
                output.timeline += 2;
            }
            *exchange.mouse.lock().unwrap() = Default::default();
            output.publish_ports(game, auto);
            output.movie = result;
            output.phase = Phase::Paused;
            output.pending = Pending::None;
            return;
        }
        wake();
    }
}

#[cfg(test)]
pub(in crate::player) fn check_upgrade(
    game: &CartridgeSession,
    root: &Path,
    auto: Option<(usize, PakChoice)>,
    expected: [PakChoice; 4],
) {
    if expected[0] == PakChoice::Transfer {
        assert!(matches!(
            Playback::open(game, root, 1, None),
            Err(TransferPak)
        ));
    } else if auto.is_some() {
        assert!(matches!(
            Playback::open(game, root, 1, None),
            Err(Mouse | WrongHardware)
        ));
    }
    let mut movie = Playback::open(game, root, 1, auto).unwrap();
    assert_eq!(PakChoice::installed(&movie.session), expected);
    let exchange = Exchange::default();
    exchange.observation().playback = Some(PlaybackOutput::default());
    movie.step(&exchange, &mut Clock::normal(), true).unwrap();
    assert!(movie.verifier.complete());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_choices_bind_movie_playback_and_its_disposable_image() {
        let root = tempfile::tempdir().unwrap();
        let boot = |tv| {
            let mut image =
                CartridgeImage::from_bytes(crate::guest::rom(vec![0x1000_ffff, 0])).unwrap();
            image.set_console(crate::ConsoleChoices {
                save: crate::SaveChip::Eeprom4k,
                tv,
            });
            let hardware = pinch64_host::LaunchHardware::for_play(&image, None, false).hardware;
            CartridgeSession::boot_image(image, None, hardware, None).unwrap()
        };
        let game = boot(crate::TvChoice::Ntsc);
        let mut movie = super::super::Recording::capture(&game, root.path(), Render::Off).unwrap();
        movie.record(&game, [None; 4], None, &[], None);
        assert_eq!(movie.finish(), Ok(Saved(1)));
        assert!(matches!(
            Playback::open(&boot(crate::TvChoice::Auto), root.path(), 1, None),
            Err(WrongHardware)
        ));
        let playback = Playback::open(&game, root.path(), 1, None).unwrap();
        assert_eq!(
            playback
                .session
                .machine()
                .cartridge_image()
                .unwrap()
                .console(),
            game.hardware().console
        );
    }

    #[test]
    fn a_movie_from_an_older_fast_build_explains_the_timing_mismatch() {
        let root = tempfile::tempdir().unwrap();
        let mut game =
            CartridgeSession::boot(crate::guest::probe::probe(false, false), None).unwrap();
        game.set_engine(Engine::Fast);
        let mut movie = super::super::Recording::capture(&game, root.path(), Render::Off).unwrap();
        movie.timing.version -= 1;
        movie.record(&game, [None; 4], None, &[], None);
        assert_eq!(movie.finish(), Ok(Saved(1)));
        let path = root.path().join("1/input.movie");
        let text = fs::read_to_string(&path).unwrap();
        let core = text.lines().nth(1).unwrap();
        fs::write(
            &path,
            text.replace(core, &format!("core {}", "0".repeat(64))),
        )
        .unwrap();
        assert_eq!(
            Playback::open(&game, root.path(), 1, None).err(),
            Some(WrongEngine)
        );
    }

    #[test]
    fn movie_speed_changes_only_the_host_wait() {
        let exchange = Exchange::default();
        let mut clock = Clock::normal();
        let mut mixer = Mixer::movie();
        let period = Duration::from_millis(30);
        // Compare consecutive deadlines at a fixed host time. No dependency
        // on how long this thread takes to run on the test host.
        let now = Instant::now();
        for (keyboard_fast, pad_fast, limit, millis) in [
            (true, false, 0, 0),
            (false, false, 150, 30),
            (false, true, 150, 20),
            (false, false, 0, 30),
        ] {
            exchange.speed.lock().unwrap().fast_limit = limit;
            exchange.observation().playback = Some(PlaybackOutput {
                keyboard_fast,
                pad_fast,
                ..Default::default()
            });
            clock.follow_speed(&exchange, &mut mixer);
            let first = clock.delay(period, now);
            let second = clock.delay(period, now);
            assert_eq!(second - first, Duration::from_millis(millis));
            assert_eq!(
                exchange.observation().fast_forward.is_some(),
                keyboard_fast || pad_fast
            );
        }
    }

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
        assert_eq!(parse(&rows, &Timing::default()).err(), Some(TooLarge));
        assert_eq!(
            parse("pinch64-movie 2\n", &Timing::default()).err(),
            Some(Damaged)
        );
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
