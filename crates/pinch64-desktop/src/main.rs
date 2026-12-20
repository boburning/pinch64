// SPDX-License-Identifier: GPL-3.0-or-later

//! Thin SDL3 desktop adapter for the M1 direct-load diagnostic and for
//! cartridge images (`--cartridge`).
//!
//! The guest machine, guest time and snapshots belong to `pinch64-core`, and
//! the session around them to `pinch64-host`. This binary owns only the host
//! side: window and presentation, keyboard and gamepad input, audio output,
//! host-clock pacing and state files.

#![forbid(unsafe_code)]

mod cartridge;
mod control;

use clap::{CommandFactory as _, Parser, ValueEnum};
use pinch64_host::{self as host, FieldOutcome, Pacer, Session, script, write_state};
use pinch64_sdl::{Sound, diagnostic, gamepad, input};
use sdl3::event::Event;
use sdl3::keyboard::Scancode;
use sdl3::pixels::{Color, PixelFormat};
use sdl3::render::{FRect, ScaleMode};
use sdl3::sys::render::SDL_RendererLogicalPresentation;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The diagnostic's nominal picture; the window keeps this aspect.
const VIEW: (u32, u32) = (320, 240);

#[derive(Parser)]
#[command(
    name = "pinch64-desktop",
    version,
    about = "Run an M1 direct-load diagnostic program or a cartridge image in a desktop window",
    after_help = "Keys: arrows stick; X A, C B, Z Z, Enter Start; T/G/F/H D-pad; A L, S R; \
                  I/K/J/L C-buttons; F1 reset, F5 save state, F7 load state, Esc quit."
)]
struct Options {
    /// Raw program loaded at RDRAM 0x1000 and entered at 0xFFFFFFFFA0001000
    /// (the M1 direct test loader), or with --cartridge a cartridge image.
    program: PathBuf,
    /// Boot a raw or ZIP-compressed cartridge image through its own IPL3.
    #[arg(long, conflicts_with_all = ["state", "save_state_at", "restore"])]
    cartridge: bool,
    /// Install an Expansion Pak (8 MiB RDRAM). Cartridge diagnostics default to 4 MiB.
    #[arg(long, requires = "cartridge")]
    expansion_pak: bool,
    /// Commit EEPROM writes with each SI reply (declared homebrew EEPROM only).
    #[arg(long, requires = "cartridge")]
    buffered_eeprom: bool,
    /// Choose a game by its number in the ZIP listing, starting at 1.
    #[arg(long, value_name = "NUMBER", requires = "cartridge", value_parser = clap::value_parser!(u64).range(1..))]
    archive_entry: Option<u64>,
    /// Cartridge CPU engine. Defaults to reference. Native requires a
    /// native-cpu build and falls back to reference for uncovered work.
    #[arg(long, value_enum, requires = "cartridge")]
    engine: Option<CartridgeEngine>,
    /// Fail the run at exit, including a control client's quit, unless
    /// generated code retired guest instructions since the last reset, state
    /// load or restore: a run that only fell back to the reference
    /// interpreter is an error. Needs --engine native.
    #[arg(long, requires = "engine")]
    require_native_retirement: bool,
    /// The cartridge's save file: read at boot if it exists, and replaced
    /// whenever the guest's committed save changes. Without it a changed save
    /// is not kept.
    #[arg(long, value_name = "FILE", requires = "cartridge")]
    save: Option<PathBuf>,
    /// The cartridge's real-time clock file, for a cartridge with a Joybus
    /// clock: 32 bytes in the layout ares uses. Read at boot if it exists
    /// and counted on by the time since it was written; a new clock starts
    /// at the local date and time. A block the guest writes is saved at the
    /// end of its field, and the time at exit. Without it the clock starts
    /// at local time each launch.
    #[arg(long, value_name = "FILE", requires = "cartridge")]
    clock: Option<PathBuf>,
    /// Insert a Controller Pak in controller 1, with this file as its memory:
    /// read at boot if it exists (exactly 32 KiB), and replaced whenever the
    /// guest's committed Pak contents change. A missing file starts as an
    /// unformatted, all-zero Pak.
    #[arg(long, value_name = "FILE", requires = "cartridge")]
    controller_pak: Option<PathBuf>,
    /// Insert a Rumble Pak in controller 1. While the guest runs its motor,
    /// controller 1's gamepad vibrates.
    #[arg(long, requires = "cartridge", conflicts_with = "controller_pak")]
    rumble_pak: bool,
    /// Insert a Controller Pak in controller PORT (2 to 4), with FILE as its
    /// memory, as --controller-pak does for controller 1. Repeat for more
    /// controllers.
    #[arg(long, value_name = "PORT=FILE", requires = "cartridge", value_parser = port_file)]
    port_controller_pak: Vec<(usize, PathBuf)>,
    /// Insert a Rumble Pak in controller PORT (2 to 4). While the guest runs
    /// its motor, that controller's gamepad vibrates. Repeat for more
    /// controllers.
    #[arg(
        long,
        value_name = "PORT",
        requires = "cartridge",
        value_parser = clap::value_parser!(u8).range(2..=4)
    )]
    port_rumble_pak: Vec<u8>,
    /// Insert a Transfer Pak in controller 1 holding the Game Boy or Game Boy
    /// Color cartridge of this ROM image (ROM-only, MBC1, MBC2, MBC3 with or
    /// without its timer, MBC5, or the Game Boy Camera with its saved photos
    /// but no live capture).
    #[arg(
        long,
        value_name = "GB_ROM",
        requires = "cartridge",
        conflicts_with_all = ["controller_pak", "rumble_pak"]
    )]
    transfer_pak: Option<PathBuf>,
    /// The save file of --transfer-pak's Game Boy cartridge: its RAM and, for
    /// an MBC3 timer, a clock footer in the layout BGB and SameBoy use. Read
    /// at boot if it exists; a file of RAM alone starts the timer at day 0.
    /// A RAM change is written at the end of its field with the clock, and a
    /// clock that counted on or that the guest set is written at exit.
    /// Without it a changed Game Boy save is not kept.
    #[arg(long, value_name = "FILE", requires = "transfer_pak")]
    game_boy_save: Option<PathBuf>,
    /// Insert a Transfer Pak in controller PORT (2 to 4) holding the Game
    /// Boy cartridge of GB_ROM, as --transfer-pak does for controller 1.
    /// Repeat for more controllers.
    #[arg(long, value_name = "PORT=GB_ROM", requires = "cartridge", value_parser = port_file)]
    port_transfer_pak: Vec<(usize, PathBuf)>,
    /// The save file of the Game Boy cartridge in controller PORT's Transfer
    /// Pak, as --game-boy-save is for controller 1. Repeat for more
    /// controllers.
    #[arg(long, value_name = "PORT=FILE", requires = "port_transfer_pak", value_parser = port_file)]
    port_game_boy_save: Vec<(usize, PathBuf)>,
    /// Window size as a multiple of 320x240.
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u32).range(1..=8))]
    scale: u32,
    /// Exit after this many guest fields. Queued audio is played out first.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    frames: Option<u64>,
    /// Run fields as fast as the host allows instead of at the guest field rate.
    #[arg(long)]
    no_pacing: bool,
    /// After the last field (--frames, or the end of a replayed recording),
    /// save the presented window as BMP (use --scale 1 for 1:1 pixels).
    #[arg(long)]
    screenshot: Option<PathBuf>,
    /// File used by F5/F7. Without it, F5/F7 use one in-memory slot.
    #[arg(long)]
    state: Option<PathBuf>,
    /// Replay controller input from a per-field script instead of the keyboard.
    #[arg(long, value_name = "SCRIPT")]
    input: Option<PathBuf>,
    /// Write the controller input used, per field, as a script on exit.
    #[arg(long, value_name = "SCRIPT")]
    record: Option<PathBuf>,
    /// Write the guest PCM, as interleaved signed 16-bit little-endian
    /// stereo, before host resampling.
    #[arg(long, value_name = "FILE")]
    audio_dump: Option<PathBuf>,
    /// Write one line per field: the canonical state digest, the field's new
    /// scanout and the delivered PCM (pinch64-host's trace format).
    #[arg(long, value_name = "FILE")]
    trace: Option<PathBuf>,
    /// Save state to the --state file at the boundary before this field.
    /// It is an error if the run ends without reaching that boundary.
    #[arg(long, value_name = "FIELD", requires = "state")]
    save_state_at: Option<u64>,
    /// Let an agent drive the cartridge session with virtual gamepads: listen
    /// on a loopback port and write its address and token to FILE, which must
    /// not exist. The session starts paused and runs fields only when the
    /// client steps it (see the README's Agent control section).
    #[arg(
        long,
        value_name = "FILE",
        requires = "cartridge",
        conflicts_with = "input"
    )]
    control: Option<PathBuf>,
    /// Under --control, let controller 1 disconnect like the others.
    /// The keyboard still operates emulator shortcuts.
    #[arg(long, requires = "control")]
    control_gamepads_only: bool,
    /// Write one JSON line to stdout when control is ready or startup fails.
    #[arg(long, requires = "control")]
    startup_json: bool,
    /// Restore this state file before the first field.
    #[arg(long, value_name = "FILE")]
    restore: Option<PathBuf>,
    /// Number the first field after --restore, as the field the state was saved before.
    #[arg(long, value_name = "FIELD", default_value_t = 0, requires = "restore")]
    from_field: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CartridgeEngine {
    Reference,
    Native,
}

/// A `PORT=FILE` argument: a controller port from 2 to 4 and a file.
fn port_file(text: &str) -> Result<(usize, PathBuf), String> {
    let (port, file) = text
        .split_once('=')
        .ok_or("expected PORT=FILE, such as 2=player2.pak or 2=game.gb")?;
    let port = match port {
        "2" => 2,
        "3" => 3,
        "4" => 4,
        _ => return Err(format!("{port} is not a controller port from 2 to 4")),
    };
    if file.is_empty() {
        return Err("expected a file after PORT=".to_owned());
    }
    Ok((port, PathBuf::from(file)))
}

fn main() -> ExitCode {
    let options = Options::parse();
    if options.require_native_retirement && options.engine != Some(CartridgeEngine::Native) {
        Options::command()
            .error(
                clap::error::ErrorKind::ArgumentConflict,
                "--require-native-retirement requires --engine native",
            )
            .exit();
    }
    let result = if options.cartridge {
        cartridge::run(&options)
    } else {
        run(&options)
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            diagnostic!("pinch64-desktop: {message}");
            ExitCode::FAILURE
        }
    }
}

impl Options {
    fn read_only_files(&self) -> Vec<(&'static str, &Path)> {
        [
            Some(("program", self.program.as_path())),
            self.transfer_pak
                .as_deref()
                .map(|path| ("--transfer-pak", path)),
            self.input.as_deref().map(|path| ("--input", path)),
            self.restore.as_deref().map(|path| ("--restore", path)),
        ]
        .into_iter()
        .flatten()
        .chain(
            self.port_transfer_pak
                .iter()
                .map(|(_, path)| ("--port-transfer-pak", path.as_path())),
        )
        .collect()
    }

    fn diagnostic_outputs(&self) -> Vec<(&'static str, &Path)> {
        [
            ("--trace", &self.trace),
            ("--record", &self.record),
            ("--audio-dump", &self.audio_dump),
            ("--screenshot", &self.screenshot),
            ("--state", &self.state),
            ("--control", &self.control),
        ]
        .into_iter()
        .filter_map(|(name, path)| path.as_deref().map(|path| (name, path)))
        .collect()
    }
}

fn run(options: &Options) -> Result<(), String> {
    host::check_output_paths(&options.read_only_files(), &options.diagnostic_outputs())?;
    let program = std::fs::read(&options.program)
        .map_err(|e| format!("cannot read {}: {e}", options.program.display()))?;
    let mut session = Session::load(&program)
        .map_err(|e| format!("cannot load {}: {e}", options.program.display()))?;
    let program_id = host::sha256_hex(&program);
    let mut start = match &options.restore {
        Some(path) => {
            let bytes =
                std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            let not_restored =
                |e: host::StateError| format!("{} not restored: {e}", path.display());
            session.restore_state(&bytes).map_err(not_restored)?;
            script::Start::State {
                sha256: host::state_sha256(&bytes).map_err(not_restored)?,
                field: options.from_field,
            }
        }
        None => script::Start::Fresh,
    };
    if let Some(field) = options.save_state_at
        && field < start.field()
    {
        return Err(format!(
            "--save-state-at {field} is before the first field, {}",
            start.field()
        ));
    }
    let script = options
        .input
        .as_deref()
        .map(|path| load_script(path, &program_id, &mut start))
        .transpose()?;
    if script
        .as_ref()
        .is_some_and(script::Script::disconnects_primary)
    {
        return Err("an empty controller 1 requires --cartridge".to_owned());
    }
    if script.as_ref().is_some_and(script::Script::has_ports) {
        diagnostic!(
            "the diagnostic reads controller 1 only: the script's lines for controllers 2-4 are ignored"
        );
    }
    let mut recorder = script::Recorder::new(&program_id, &start);
    let mut trace = match &options.trace {
        Some(path) => Some(std::io::BufWriter::new(
            host::create_output_stream(path)
                .map_err(|e| format!("cannot create {}: {e}", path.display()))?,
        )),
        None => None,
    };
    // A reset or a state load from the keyboard leaves the recorded timeline.
    let mut replayable = true;
    let mut recorded_until = None;
    let mut saved = false;
    let script_end = script.as_ref().and_then(script::Script::end);
    // The run stopped where a replayed recording ends.
    let mut ended = false;
    let mut screenshot_taken = false;

    let sdl = sdl3::init().map_err(|e| e.to_string())?;
    let video = sdl.video().map_err(|e| e.to_string())?;
    let window = video
        .window(
            "Pinch64 (M1 direct-load diagnostic)",
            VIEW.0 * options.scale,
            VIEW.1 * options.scale,
        )
        .resizable()
        .build()
        .map_err(|e| e.to_string())?;
    let mut canvas = sdl3::render::create_renderer(window, None).map_err(|e| e.to_string())?;
    canvas
        .set_logical_size(VIEW.0, VIEW.1, SDL_RendererLogicalPresentation::LETTERBOX)
        .map_err(|e| e.to_string())?;
    let creator = canvas.texture_creator();
    let mut texture = None;
    let mut pixels = Vec::new();
    let mut sound = Sound::with_dump(&sdl, options.audio_dump.as_deref())?;
    let mut gamepads = open_gamepads(&sdl);
    let mut pump = sdl.event_pump().map_err(|e| e.to_string())?;
    let mut pacer = Pacer::new(host::field_rate());
    let mut slot = None;
    let mut reported = Reported::default();
    let mut fields = start.field();
    let mut run = 0u64;

    'fields: loop {
        for event in pump.poll_iter() {
            if let Some(gamepads) = gamepads.as_mut() {
                gamepads.event(&event);
            }
            sound.event(&event);
            match event {
                Event::Quit { .. }
                | Event::KeyDown {
                    scancode: Some(Scancode::Escape),
                    ..
                } => break 'fields,
                Event::KeyDown {
                    scancode: Some(key),
                    repeat: false,
                    ..
                } => {
                    let changed = command(key, &mut session, &mut slot, options, &mut sound);
                    // A reset or restored state resumes a halted guest.
                    reported.halt &= !changed;
                    if changed && replayable {
                        let scheduled = options.save_state_at.is_some() && !saved;
                        if let Some(note) = timeline_left(options, trace.is_some(), scheduled) {
                            replayable = false;
                            recorded_until = Some(fields);
                            diagnostic!("{note} before field {fields}");
                        }
                    }
                }
                _ => {}
            }
        }
        // An empty recording: it ends where this run starts.
        if script_end.is_some_and(|end| fields >= end) {
            diagnostic!("the input script ends before field {fields}: no field was run");
            ended = true;
            break;
        }
        if replayable && options.save_state_at == Some(fields) {
            save_state(&session, options)?;
            saved = true;
        }
        let held = pump.keyboard_state();
        let pads = gamepads
            .as_ref()
            .map_or([None; gamepad::PORTS], gamepad::Gamepads::states);
        // The diagnostic program reads port 1 only, and records only it.
        let state = gamepad::field_input(
            script.as_ref().map(|script| script.ports_at(fields)),
            input::controller(|key| held.is_scancode_pressed(key)),
            pads,
        )[0]
        .expect("the diagnostic requires controller 1");
        if replayable {
            recorder.record(fields, [Some(state), None, None, None]);
        }
        if let FieldOutcome::Halted(exit) = session.run_field(state)
            && !reported.halt
        {
            reported.halt = true;
            diagnostic!("guest stopped: {exit:?} (F1 resets, F7 restores)");
        }
        let batch = session.take_audio();
        if let Some(batch) = &batch {
            if batch.incomplete && !reported.audio_gap {
                reported.audio_gap = true;
                diagnostic!("guest audio capture was incomplete: delivering what was captured");
            }
            sound.play(&sdl, batch)?;
        } else {
            sound.guest_silent();
        }
        // The field's new scanout, for the trace; the window keeps showing
        // the last one when there is none.
        let mut scanout = None;
        match session.video() {
            Ok(Some(frame)) => {
                host::to_xrgb8888(frame, &mut pixels);
                scanout = Some((frame.width, frame.height));
                let size = (u32::from(frame.width), u32::from(frame.height));
                if texture.as_ref().is_none_or(|(_, current)| *current != size) {
                    let mut created = creator
                        .create_texture_streaming(PixelFormat::XRGB8888, size.0, size.1)
                        .map_err(|e| e.to_string())?;
                    created.set_scale_mode(ScaleMode::Nearest);
                    texture = Some((created, size));
                }
                let (target, _) = texture.as_mut().expect("created above");
                let bytes: Vec<u8> = pixels.iter().flat_map(|p| p.to_ne_bytes()).collect();
                target
                    .update(None, &bytes, size.0 as usize * 4)
                    .map_err(|e| e.to_string())?;
            }
            Ok(None) => {}
            Err(error) if !reported.video => {
                reported.video = true;
                diagnostic!("guest scanout is outside the diagnostic subset: {error:?}");
            }
            Err(_) => {}
        }

        canvas.set_draw_color(Color::BLACK);
        canvas.clear();
        if let Some((target, _)) = &texture {
            let view = FRect::new(0.0, 0.0, VIEW.0 as f32, VIEW.1 as f32);
            canvas.copy(target, None, view).map_err(|e| e.to_string())?;
        }
        if let Some(trace) = trace.as_mut().filter(|_| replayable) {
            let line = host::trace_line(
                fields,
                &session.machine().state_digest(),
                scanout.map(|(width, height)| (width, height, pixels.as_slice())),
                batch.as_ref().map_or(&[][..], |batch| &batch.samples),
            );
            writeln!(trace, "{line}").map_err(|e| format!("cannot write the trace: {e}"))?;
        }
        fields += 1;
        run += 1;
        // The run ends after --frames fields, or where a replayed recording
        // ends; either way the screenshot is of the last field run.
        let at_end = script_end.is_some_and(|end| fields >= end);
        if at_end && !options.frames.is_some_and(|limit| run >= limit) {
            diagnostic!("the input script ends before field {fields}");
        }
        ended |= at_end;
        let last = at_end || options.frames.is_some_and(|limit| run >= limit);
        if last && let Some(path) = &options.screenshot {
            let shot = canvas.read_pixels(None).map_err(|e| e.to_string())?;
            save_screenshot(path, &shot)?;
            screenshot_taken = true;
        }
        canvas.present();
        if last {
            break;
        }
        if !options.no_pacing {
            pacer.wait();
        }
    }
    if replayable && options.save_state_at == Some(fields) && !saved {
        save_state(&session, options)?;
        saved = true;
    }
    if let Some(trace) = &mut trace {
        trace
            .flush()
            .map_err(|e| format!("cannot write the trace: {e}"))?;
    }
    sound.drain_if(options.frames.is_some() || ended)?;
    if let Some(path) = &options.record {
        write_recording(path, &recorder.finish(recorded_until.unwrap_or(fields)))
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    if options.screenshot.is_some() && !screenshot_taken {
        let note = if run == 0 {
            "no field was run: no screenshot was taken"
        } else {
            "no screenshot was taken: the run ended before --frames fields or the end of a replayed recording"
        };
        diagnostic!("{note}");
    }
    if let Some(field) = options.save_state_at
        && !saved
    {
        return Err(if replayable {
            format!("the run ended before field {field}: no state was saved")
        } else {
            format!(
                "a reset or state load left the timeline before field {field}: no state was saved"
            )
        });
    }
    Ok(())
}

/// Read `--input` and refuse a script for another program or start, or one
/// that ends before the run's first field. For a boot with a cartridge
/// clock, `start` first takes the clock the script records, and the caller
/// boots with it.
fn load_script(
    path: &Path,
    program_id: &str,
    start: &mut script::Start,
) -> Result<script::Script, String> {
    let script = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))
        .and_then(|text| {
            script::Script::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
        })?;
    start.adopt_recorded_clock(script.start());
    script
        .check(program_id, start)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(end) = script.end()
        && end < start.field()
    {
        return Err(format!(
            "the input script ends before field {end}, before this run's first field, {}",
            start.field()
        ));
    }
    Ok(script)
}

/// SDL's gamepads, or `None`, reported, when SDL cannot start them.
fn open_gamepads(sdl: &sdl3::Sdl) -> Option<gamepad::Gamepads> {
    sdl.gamepad()
        .inspect_err(|e| diagnostic!("no gamepads ({e})"))
        .ok()
        .map(gamepad::Gamepads::new)
}

/// A reset or state load from the keyboard leaves the recorded timeline: what
/// it stops, as a note to finish with the field, or `None` if nothing is
/// running that describes the timeline.
fn timeline_left(options: &Options, trace: bool, scheduled: bool) -> Option<String> {
    let stopped: Vec<&str> = [
        (options.record.is_some(), "recording"),
        (trace, "trace"),
        (scheduled, "scheduled state save"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .collect();
    let (last, rest) = stopped.split_last()?;
    let (names, verb) = if rest.is_empty() {
        (last.to_string(), "stops")
    } else {
        (format!("{} and {last}", rest.join(", ")), "stop")
    };
    Some(format!("reset or state load: the {names} {verb}"))
}

fn save_screenshot(path: &Path, shot: &sdl3::surface::SurfaceRef) -> Result<(), String> {
    encode_bmp(shot)
        .and_then(|bytes| replace_output(path, &bytes).map_err(|e| e.to_string()))
        .map_err(|e| format!("cannot save {}: {e}", path.display()))
}

fn encode_bmp(shot: &sdl3::surface::SurfaceRef) -> Result<Vec<u8>, String> {
    use std::io::Seek;

    // SDL multiplies pitch by height as a signed int. Bound both the
    // source pitch and any conversion to padded 24-bit or 32-bit rows.
    let size = shot
        .width()
        .checked_mul(4)
        .and_then(|row| row.max(shot.pitch()).checked_mul(shot.height()))
        .filter(|&size| size <= i32::MAX as u32)
        .ok_or("screenshot too large for BMP")?;
    // Allow a file header, a V5 DIB header and a full 256-entry palette.
    // SDL rewinds to fill the header, then returns to the end.
    let capacity = size as usize + 14 + 124 + 256 * 4;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(capacity)
        .map_err(|e| e.to_string())?;
    bytes.resize(capacity, 0);
    let length = {
        let mut stream =
            sdl3::iostream::IOStream::from_bytes_mut(&mut bytes).map_err(|e| e.to_string())?;
        shot.save_bmp_rw(&mut stream).map_err(|e| e.to_string())?;
        stream.stream_position().map_err(|e| e.to_string())? as usize
    };
    bytes.truncate(length);
    Ok(bytes)
}

fn write_recording(path: &Path, script: &str) -> Result<(), host::WriteStateError> {
    replace_output(path, script.as_bytes())
}

fn replace_output(path: &Path, bytes: &[u8]) -> Result<(), host::WriteStateError> {
    // A writable parent alone can permit replacement of a read-only file.
    // Keep the previous write-access check without truncating the old file.
    if path.try_exists()? {
        std::fs::OpenOptions::new().write(true).open(path)?;
    }
    write_state(path, bytes)
}

fn save_state(session: &Session, options: &Options) -> Result<(), String> {
    let path = options.state.as_ref().expect("clap requires --state");
    write_state(path, &session.save_state())
        .map_err(|e| format!("cannot save state to {}: {e}", path.display()))
}

/// Reset and state keys. Failures are reported and leave the session running.
/// Returns whether the guest timeline changed (a reset or a restored state).
fn command(
    key: Scancode,
    session: &mut Session,
    slot: &mut Option<Vec<u8>>,
    options: &Options,
    sound: &mut Sound,
) -> bool {
    match key {
        Scancode::F1 => {
            session.reset();
            sound.clear();
            true
        }
        Scancode::F5 => {
            let bytes = session.save_state();
            if let Some(path) = &options.state
                && let Err(e) = write_state(path, &bytes)
            {
                diagnostic!("cannot save state to {}: {e}", path.display());
                return false;
            }
            *slot = Some(bytes);
            false
        }
        Scancode::F7 => {
            let bytes = match &options.state {
                Some(path) => match std::fs::read(path) {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        diagnostic!("cannot read state from {}: {e}", path.display());
                        return false;
                    }
                },
                None => match slot {
                    Some(bytes) => bytes.clone(),
                    None => return false,
                },
            };
            match session.restore_state(&bytes) {
                Ok(()) => {
                    sound.clear();
                    true
                }
                Err(e) => {
                    diagnostic!("state not restored: {e}");
                    false
                }
            }
        }
        _ => false,
    }
}

#[derive(Default)]
struct Reported {
    halt: bool,
    audio_gap: bool,
    video: bool,
}
