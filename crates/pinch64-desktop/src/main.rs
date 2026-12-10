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
mod gamepad;
mod input;

use clap::{Parser, ValueEnum};
use pinch64_core::AudioBatch;
use pinch64_host::{self as host, FieldOutcome, Session, script};
use sdl3::AudioSubsystem;
use sdl3::audio::{AudioFormat, AudioSpec, AudioStreamOwner};
use sdl3::event::Event;
use sdl3::keyboard::Scancode;
use sdl3::pixels::{Color, PixelFormat};
use sdl3::render::{FRect, ScaleMode};
use sdl3::sys::render::SDL_RendererLogicalPresentation;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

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
    /// Boot PROGRAM as a cartridge image (.z64, .v64 or .n64 byte order)
    /// through its own IPL3.
    #[arg(long, conflicts_with_all = ["state", "save_state_at", "restore"])]
    cartridge: bool,
    /// Cartridge CPU engine. Defaults to reference. Native requires a
    /// native-cpu build and falls back to reference for uncovered work.
    #[arg(long, value_enum, requires = "cartridge")]
    engine: Option<CartridgeEngine>,
    /// The cartridge's save file: read at boot if it exists, and replaced
    /// whenever the guest's committed save changes. Without it a changed save
    /// is not kept.
    #[arg(long, value_name = "FILE", requires = "cartridge")]
    save: Option<PathBuf>,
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
        .ok_or("expected PORT=FILE, such as 2=player2.pak")?;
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
    let result = if options.cartridge {
        cartridge::run(&options)
    } else {
        run(&options)
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("pinch64-desktop: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(options: &Options) -> Result<(), String> {
    let program = std::fs::read(&options.program)
        .map_err(|e| format!("cannot read {}: {e}", options.program.display()))?;
    let mut session = Session::load(&program)
        .map_err(|e| format!("cannot load {}: {e}", options.program.display()))?;
    let program_id = host::sha256_hex(&program);
    let start = match &options.restore {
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
        .map(|path| load_script(path, &program_id, &start))
        .transpose()?;
    if script.as_ref().is_some_and(script::Script::has_ports) {
        eprintln!(
            "the diagnostic reads controller 1 only: the script's lines for controllers 2-4 are ignored"
        );
    }
    let mut recorder = script::Recorder::new(&program_id, &start);
    let mut trace = match &options.trace {
        Some(path) => Some(std::io::BufWriter::new(
            std::fs::File::create(path)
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
    // Without sound output the diagnostic still runs: video, input, state and
    // --audio-dump do not need it.
    let audio = sdl
        .audio()
        .inspect_err(|e| eprintln!("no audio output ({e}); continuing without sound"))
        .ok();
    let window = video
        .window(
            "Pinch64 (M1 direct-load diagnostic)",
            VIEW.0 * options.scale,
            VIEW.1 * options.scale,
        )
        .resizable()
        .build()
        .map_err(|e| e.to_string())?;
    let mut canvas = window.into_canvas();
    canvas
        .set_logical_size(VIEW.0, VIEW.1, SDL_RendererLogicalPresentation::LETTERBOX)
        .map_err(|e| e.to_string())?;
    let creator = canvas.texture_creator();
    let mut texture = None;
    let mut pixels = Vec::new();
    let mut sound = Sound {
        // A missing audio subsystem was reported above.
        reported: audio.is_none(),
        ..Sound::default()
    };
    if let Some(path) = &options.audio_dump {
        let file = std::fs::File::create(path)
            .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        sound.dump = Some(std::io::BufWriter::new(file));
    }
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
                            eprintln!("{note} before field {fields}");
                        }
                    }
                }
                _ => {}
            }
        }
        // An empty recording: it ends where this run starts.
        if script_end.is_some_and(|end| fields >= end) {
            eprintln!("the input script ends before field {fields}: no field was run");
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
        let (state, _) = gamepad::field_input(
            script
                .as_ref()
                .map(|script| (script.state_at(fields), [None; gamepad::PORTS - 1])),
            input::controller(|key| held.is_scancode_pressed(key)),
            pads,
        );
        if replayable {
            recorder.record(fields, state, [None; gamepad::PORTS - 1]);
        }
        if let FieldOutcome::Halted(exit) = session.run_field(state)
            && !reported.halt
        {
            reported.halt = true;
            eprintln!("guest stopped: {exit:?} (F1 resets, F7 restores)");
        }
        let batch = session.take_audio();
        if let Some(batch) = &batch {
            if batch.incomplete && !reported.audio_gap {
                reported.audio_gap = true;
                eprintln!("guest audio capture was incomplete: delivering what was captured");
            }
            sound.play(audio.as_ref(), batch)?;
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
                eprintln!("guest scanout is outside the diagnostic subset: {error:?}");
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
            eprintln!("the input script ends before field {fields}");
        }
        ended |= at_end;
        let last = at_end || options.frames.is_some_and(|limit| run >= limit);
        if last && let Some(path) = &options.screenshot {
            let shot = canvas.read_pixels(None).map_err(|e| e.to_string())?;
            shot.save_bmp(path)
                .map_err(|e| format!("cannot save {}: {e}", path.display()))?;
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
        std::fs::write(path, recorder.finish(recorded_until.unwrap_or(fields)))
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    if options.screenshot.is_some() && !screenshot_taken {
        let note = if run == 0 {
            "no field was run: no screenshot was taken"
        } else {
            "no screenshot was taken: the run ended before --frames fields or the end of a replayed recording"
        };
        eprintln!("{note}");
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
/// that ends before the run's first field.
fn load_script(
    path: &Path,
    program_id: &str,
    start: &script::Start,
) -> Result<script::Script, String> {
    let script = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))
        .and_then(|text| {
            script::Script::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
        })?;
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
        .inspect_err(|e| eprintln!("no gamepads ({e}); the keyboard still plays controller 1"))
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
                eprintln!("cannot save state to {}: {e}", path.display());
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
                        eprintln!("cannot read state from {}: {e}", path.display());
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
                    eprintln!("state not restored: {e}");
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

/// Write a state file through a temporary file and a rename, so a failed
/// write leaves the previous state in place and no temporary file it created
/// behind. The data is flushed to disk before the rename, and on Unix the
/// rename itself after it; a failure of that last step is reported but does
/// not fail the save, which has already replaced the file. The new file
/// takes the mode (on Windows, the read-only flag) of the one it replaces,
/// and a failure to set it fails the write; owner and ACLs are not copied. A
/// symlinked path keeps its link: the file it names is replaced.
fn write_state(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    let shown = path;
    let resolved;
    let path = if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        match std::fs::canonicalize(path) {
            Ok(target) => {
                resolved = target;
                &resolved
            }
            // A dangling link is replaced by the new file.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => path,
            Err(e) => return Err(e),
        }
    } else {
        path
    };
    // The replacement takes the mode (on Windows, the read-only flag) of the
    // file it replaces.
    let permissions = match std::fs::metadata(path) {
        Ok(metadata) => Some(metadata.permissions()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let partial = path.with_added_extension("partial");
    let mut file = std::fs::File::create(&partial)?;
    // Before any data, so a private save is never readable by others. Write
    // access was fixed when the file was opened, so a read-only mode does not
    // stop the writes below.
    let written = match permissions {
        Some(permissions) => file.set_permissions(permissions),
        None => Ok(()),
    }
    .and_then(|()| file.write_all(bytes))
    .and_then(|()| file.sync_all())
    .and_then(|()| {
        drop(file);
        std::fs::rename(&partial, path)
    });
    // Only the temporary file this call opened (and truncated) is removed.
    if let Err(e) = written {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    #[cfg(unix)]
    {
        let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty());
        if let Err(e) =
            std::fs::File::open(dir.unwrap_or(Path::new("."))).and_then(|d| d.sync_all())
        {
            eprintln!(
                "saved {}, but the directory of the file it names could not be synced: {e}",
                shown.display()
            );
        }
    }
    Ok(())
}

/// Host audio output. Opened when the guest first produces PCM, at
/// [`host::OUTPUT_RATE`]; guest PCM at any guest rate is resampled to it, so a
/// guest rate change continues the same stream without a gap. The conversion
/// ratio is steered by the measured queue (at most 0.5%) to hold about
/// [`Sound::TARGET_QUEUE`] of output, which absorbs drift between guest-time
/// pacing and the device clock without accumulating latency.
///
/// The stream is opened on SDL's default playback device. When the backend
/// reports a new default, SDL moves the stream there. When the default device
/// is removed, SDL holds the stream on a silent stand-in that consumes output
/// in real time until the backend reports a new default; while it does, the
/// counters here look like normal playback. If SDL cannot move the stream, it
/// stays on the old device; if that device is later removed, SDL reports the
/// stream's own device removed, and the desktop reopens it at the next guest
/// PCM. An output that could not open at all is retried when a
/// playback device appears; a failed retry is not reported again.
struct Sound {
    /// The output stream, or `None` inside if the host could not open one.
    stream: Option<Option<AudioStreamOwner>>,
    /// SDL's id for the stream's logical device, as its device events carry it.
    device: Option<u32>,
    dump: Option<std::io::BufWriter<std::fs::File>>,
    reported: bool,
    resampler: host::Resampler,
    steering: host::QueueSteering,
    /// Reused resampler output.
    output: Vec<[i16; 2]>,
    /// Whether output has been queued since the stream opened, was cleared or
    /// the guest went silent, so a queue below [`Sound::DRY_QUEUE`] afterwards
    /// is an underrun.
    started: bool,
    stats: SoundStats,
}

/// How [`Sound::play`] treats one batch, from the measured queue alone.
#[derive(Debug, PartialEq)]
struct QueuePlan {
    /// The queue ran dry although output had started: an underrun.
    underrun: bool,
    /// Silence to queue first, so a start or restart begins at the target.
    silence: u32,
    /// The resampling ratio.
    ratio: f64,
    /// Frames the queue can still take, or `None` when it cannot be measured.
    room: Option<usize>,
}

impl QueuePlan {
    /// `queued` is the SDL queue in output frames, `None` if the query
    /// failed: an unmeasurable queue is neither steered, bounded nor counted.
    /// `started` says output has been queued since the stream opened, was
    /// cleared or the guest went silent.
    fn new(queued: Option<u32>, started: bool, steering: host::QueueSteering) -> Self {
        let Some(queued) = queued else {
            return Self {
                underrun: false,
                silence: 0,
                ratio: 1.0,
                room: None,
            };
        };
        // SDL keeps a few resampler padding frames queued when the device
        // rate is not 48 kHz, so a starved stream never reads exactly empty.
        let dry = queued < Sound::DRY_QUEUE;
        Self {
            underrun: started && dry,
            // Starting, or restarting after the queue ran dry, begins with
            // silence up to the target, so steering need not refill it slowly.
            silence: if !started || dry {
                steering.target_frames.saturating_sub(queued)
            } else {
                0
            },
            ratio: steering.ratio(queued),
            room: Some(Sound::MAX_QUEUE.saturating_sub(queued) as usize),
        }
    }
}

/// Host output health over the run, reported on exit when not clean and to
/// control clients.
#[derive(Default)]
struct SoundStats {
    /// Deliveries (one per AI rate in a field) at which the queue had run dry
    /// although the guest had produced PCM in the previous field.
    underruns: u64,
    /// Output frames discarded because the queue was already at its bound.
    dropped_frames: u64,
    /// Output frames queued, including `silence_frames`.
    written_frames: u64,
    /// Silence queued to bring a starting or restarting queue to its target.
    silence_frames: u64,
    /// Writes to the stream that SDL refused; their output was lost.
    failed_writes: u64,
    /// Playback devices SDL lists, from its added and removed events as of
    /// the last event pump. SDL reports each device present at startup as
    /// added; a driver without enumeration lists one default device.
    playback_devices: u32,
    /// Playback devices SDL reported removed, such as an unplugged headset.
    devices_removed: u64,
    /// Times SDL removed the output's own device, so it was reopened.
    outputs_lost: u64,
}

/// Whether an SDL audio device id names a physical device rather than a
/// logical one an application opened: SDL sets bit 1 for physical devices.
fn is_physical_device(id: u32) -> bool {
    id & 2 != 0
}

/// The SDL queue in output frames, or `None` if SDL cannot say. A queue too
/// large to count reads as full.
fn queued_frames(stream: &AudioStreamOwner) -> Option<u32> {
    stream
        .queued_bytes()
        .ok()
        .map(|bytes| u32::try_from(bytes / 4).unwrap_or(u32::MAX))
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            stream: None,
            device: None,
            dump: None,
            reported: false,
            resampler: host::Resampler::new(host::OUTPUT_RATE),
            steering: host::QueueSteering {
                target_frames: Self::TARGET_QUEUE,
                max_deviation: host::QueueSteering::DEFAULT_MAX_DEVIATION,
            },
            output: Vec::new(),
            started: false,
            stats: SoundStats::default(),
        }
    }
}

impl Sound {
    /// Queue depth to hold, in output frames: 50 ms, three NTSC fields.
    const TARGET_QUEUE: u32 = host::OUTPUT_RATE / 20;
    /// Bound on queued output, in output frames: 250 ms. A host running
    /// ahead of the device (such as `--no-pacing`) drops new output here
    /// instead of growing the queue and its latency without limit.
    const MAX_QUEUE: u32 = host::OUTPUT_RATE / 4;
    /// A queue below this many frames has run dry: SDL's resampler holds up
    /// to 7 padding frames that never play until the stream is flushed.
    const DRY_QUEUE: u32 = 16;

    /// The guest produced no PCM this field. A queue that drains during a
    /// guest gap is a producer stall, not a host underrun, so the next output
    /// starts afresh instead of being counted.
    fn guest_silent(&mut self) {
        self.started = false;
        // The last input frames still in the resampler's window belong to
        // the audio before the gap; they must not play after its silence.
        self.resampler.reset();
    }

    fn play(&mut self, audio: Option<&AudioSubsystem>, batch: &AudioBatch) -> Result<(), String> {
        if batch.samples.is_empty() {
            self.guest_silent();
            return Ok(());
        }
        if let Some(dump) = &mut self.dump {
            let bytes: Vec<u8> = batch
                .samples
                .as_flattened()
                .iter()
                .flat_map(|s| s.to_le_bytes())
                .collect();
            dump.write_all(&bytes)
                .map_err(|e| format!("cannot write the audio dump: {e}"))?;
        }
        if self.stream.is_none() {
            let spec = AudioSpec {
                freq: Some(host::OUTPUT_RATE as i32),
                channels: Some(2),
                format: Some(AudioFormat::s16_sys()),
            };
            let opened = audio
                .ok_or_else(|| "no audio subsystem".to_owned())
                .and_then(|audio| {
                    let stream = audio
                        .default_playback_device()
                        .open_device_stream(Some(&spec))
                        .map_err(|e| e.to_string())?;
                    stream.resume().map_err(|e| e.to_string())?;
                    Ok(stream)
                });
            let stream = opened
                .inspect_err(|e| {
                    if !std::mem::replace(&mut self.reported, true) {
                        eprintln!("cannot open audio output ({e}); continuing without sound");
                    }
                })
                .ok();
            self.device = stream
                .as_ref()
                .and_then(|stream| stream.device_id())
                .map(|id| id.id().0);
            self.stream = Some(stream);
        }
        let Some(Some(stream)) = &self.stream else {
            return Ok(());
        };
        let queued = queued_frames(stream);
        let plan = QueuePlan::new(queued, self.started, self.steering);
        if plan.underrun {
            self.stats.underruns += 1;
        }
        self.output.clear();
        self.output.resize(plan.silence as usize, [0, 0]);
        self.resampler.process(batch, plan.ratio, &mut self.output);
        if let Some(room) = plan.room
            && self.output.len() > room
        {
            self.stats.dropped_frames += (self.output.len() - room) as u64;
            self.output.truncate(room);
        }
        if self.output.is_empty() {
            return Ok(());
        }
        // Like a device that does not open, a failed write costs only sound; the
        // requested audio dump above stays a hard error.
        match stream.put_data_i16(self.output.as_flattened()) {
            Ok(()) => {
                self.started = true;
                self.stats.written_frames += self.output.len() as u64;
                self.stats.silence_frames += self.output.len().min(plan.silence as usize) as u64;
            }
            Err(e) => {
                self.stats.failed_writes += 1;
                if !std::mem::replace(&mut self.reported, true) {
                    eprintln!("audio output failed ({e}); continuing without sound");
                }
            }
        }
        Ok(())
    }

    /// Note a playback device appearing or disappearing. An output that could
    /// not open is retried at the next PCM once a device appears. An open
    /// output normally follows the default device inside SDL; if SDL instead
    /// reports the output's own device removed, it is left behind on a device
    /// that plays nothing, so it is closed and reopened at the next PCM.
    fn event(&mut self, event: &Event) {
        match *event {
            Event::AudioDeviceAdded {
                iscapture: false,
                which,
                ..
            } if is_physical_device(which) => {
                self.stats.playback_devices = self.stats.playback_devices.saturating_add(1);
                if matches!(self.stream, Some(None)) {
                    self.stream = None;
                }
            }
            Event::AudioDeviceRemoved {
                iscapture: false,
                which,
                ..
            } => {
                if is_physical_device(which) {
                    self.stats.playback_devices = self.stats.playback_devices.saturating_sub(1);
                    self.stats.devices_removed += 1;
                } else if self.stream.is_some() && self.device == Some(which) {
                    self.lost();
                }
            }
            _ => {}
        }
    }

    /// SDL removed the output's own device: drop the stream and its queue,
    /// so the next PCM opens the default device afresh.
    fn lost(&mut self) {
        self.stream = None;
        self.device = None;
        self.resampler.reset();
        self.started = false;
        self.stats.outputs_lost += 1;
        // A reopen that fails is reported, so this is not the last word.
        self.reported = false;
        eprintln!("audio output device removed; reopening at the next guest audio");
    }

    /// Drop queued output, so a reset or restore does not play the old timeline.
    fn clear(&mut self) {
        if let Some(Some(stream)) = &self.stream {
            let _ = stream.clear();
        }
        self.resampler.reset();
        self.started = false;
    }

    /// Host delivery so far, for a control client. Only queries SDL.
    fn host_audio(&self) -> control::HostAudio {
        let (output, queued_frames) = match &self.stream {
            None => ("unopened", None),
            Some(None) => ("unavailable", None),
            Some(Some(stream)) => ("open", queued_frames(stream)),
        };
        control::HostAudio {
            output,
            rate: host::OUTPUT_RATE,
            queued_frames,
            target_frames: self.steering.target_frames,
            max_frames: Self::MAX_QUEUE,
            written_frames: self.stats.written_frames,
            silence_frames: self.stats.silence_frames,
            underruns: self.stats.underruns,
            dropped_frames: self.stats.dropped_frames,
            failed_writes: self.stats.failed_writes,
            playback_devices: self.stats.playback_devices,
            devices_removed: self.stats.devices_removed,
            outputs_lost: self.stats.outputs_lost,
        }
    }

    /// Finish the dump, and with `play_out` let queued output play for at
    /// most two seconds before exit.
    fn drain_if(&mut self, play_out: bool) -> Result<(), String> {
        if let Some(dump) = &mut self.dump {
            dump.flush()
                .map_err(|e| format!("cannot write the audio dump: {e}"))?;
        }
        let SoundStats {
            underruns,
            dropped_frames,
            ..
        } = self.stats;
        if underruns > 0 || dropped_frames > 0 {
            eprintln!(
                "audio output: {underruns} underruns, {dropped_frames} frames dropped at the queue bound"
            );
        }
        if !play_out {
            return Ok(());
        }
        let Some(Some(stream)) = &self.stream else {
            return Ok(());
        };
        let _ = stream.flush();
        let deadline = Instant::now() + Duration::from_secs(2);
        while stream.queued_bytes().is_ok_and(|n| n > 0) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }
}

/// Presents one guest field per host period. A host that falls more than a
/// few fields behind restarts the schedule rather than running a burst.
struct Pacer {
    period: Duration,
    next: Instant,
}

impl Pacer {
    const MAX_LAG: u32 = 4;

    fn new(fields_per_second: f64) -> Self {
        Self {
            period: Duration::from_secs_f64(1.0 / fields_per_second),
            next: Instant::now(),
        }
    }

    fn wait(&mut self) {
        self.wait_for(self.period);
    }

    /// Wait until `period` after the previous deadline.
    fn wait_for(&mut self, period: Duration) {
        self.period = period;
        self.next += self.period;
        let now = Instant::now();
        if now > self.next + self.period * Self::MAX_LAG {
            self.next = now;
        } else if self.next > now {
            thread::sleep(self.next - now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steering() -> host::QueueSteering {
        Sound::default().steering
    }

    #[test]
    fn a_first_batch_starts_at_the_target_without_an_underrun() {
        let plan = QueuePlan::new(Some(0), false, steering());
        assert!(!plan.underrun);
        assert_eq!(plan.silence, Sound::TARGET_QUEUE);
        assert_eq!(plan.room, Some(Sound::MAX_QUEUE as usize));
    }

    #[test]
    fn a_dry_queue_after_output_is_an_underrun_and_refills() {
        // Seven padding frames are what SDL keeps off 48 kHz devices.
        let plan = QueuePlan::new(Some(7), true, steering());
        assert!(plan.underrun);
        assert_eq!(plan.silence, Sound::TARGET_QUEUE - 7);
        assert!(plan.ratio > 1.0);
    }

    #[test]
    fn a_healthy_queue_gets_no_silence_and_is_bounded() {
        let plan = QueuePlan::new(Some(Sound::TARGET_QUEUE), true, steering());
        assert_eq!(
            plan,
            QueuePlan {
                underrun: false,
                silence: 0,
                ratio: 1.0,
                room: Some((Sound::MAX_QUEUE - Sound::TARGET_QUEUE) as usize),
            }
        );
        let full = QueuePlan::new(Some(Sound::MAX_QUEUE + 10), true, steering());
        assert_eq!(full.room, Some(0));
        assert!(full.ratio < 1.0);
    }

    #[test]
    fn an_unmeasurable_queue_is_left_alone() {
        let plan = QueuePlan::new(None, true, steering());
        assert_eq!(
            plan,
            QueuePlan {
                underrun: false,
                silence: 0,
                ratio: 1.0,
                room: None,
            }
        );
    }

    /// A physical playback device id, as SDL assigns them: bit 0 playback,
    /// bit 1 physical.
    const PHYSICAL: u32 = (5 << 2) | 3;
    /// A logical playback device id, such as the desktop's own stream.
    const LOGICAL: u32 = (6 << 2) | 1;

    fn device(added: bool, iscapture: bool) -> Event {
        device_id(added, iscapture, PHYSICAL)
    }

    fn device_id(added: bool, iscapture: bool, which: u32) -> Event {
        if added {
            Event::AudioDeviceAdded {
                timestamp: 0,
                which,
                iscapture,
            }
        } else {
            Event::AudioDeviceRemoved {
                timestamp: 0,
                which,
                iscapture,
            }
        }
    }

    #[test]
    fn a_removed_output_device_is_dropped_and_reopened() {
        // `Some(None)` stands in for an open stream, which needs SDL.
        let mut sound = Sound {
            stream: Some(None),
            device: Some(LOGICAL),
            started: true,
            reported: true,
            ..Sound::default()
        };
        // Another application's logical device is no concern of ours.
        sound.event(&device_id(false, false, LOGICAL + 4));
        assert!(sound.stream.is_some());
        assert_eq!(sound.stats.devices_removed, 0);
        sound.event(&device_id(false, false, LOGICAL));
        assert!(
            sound.stream.is_none(),
            "the next PCM opens the default device"
        );
        assert_eq!(sound.device, None);
        assert!(!sound.started, "the reopened queue starts from silence");
        assert!(!sound.reported, "a failed reopen is reported");
        assert_eq!(sound.stats.outputs_lost, 1);
        assert_eq!(sound.stats.devices_removed, 0, "not a physical device");
        assert_eq!(sound.stats.playback_devices, 0);
    }

    #[test]
    fn playback_device_events_are_counted_and_capture_ignored() {
        let mut sound = Sound::default();
        sound.event(&device(true, false));
        sound.event(&device(true, false));
        sound.event(&device(true, true));
        sound.event(&device(false, true));
        sound.event(&device(false, false));
        assert_eq!(sound.stats.playback_devices, 1);
        assert_eq!(sound.stats.devices_removed, 1);
        // A removal SDL reports before its addition never wraps the count.
        let mut early = Sound::default();
        early.event(&device(false, false));
        assert_eq!(early.stats.playback_devices, 0);
        assert_eq!(early.stats.devices_removed, 1);
    }

    #[test]
    fn an_unavailable_output_is_retried_when_a_playback_device_appears() {
        let mut sound = Sound {
            stream: Some(None),
            ..Sound::default()
        };
        sound.event(&device(true, true));
        assert!(
            matches!(sound.stream, Some(None)),
            "a capture device is no output"
        );
        sound.event(&device(false, false));
        assert!(matches!(sound.stream, Some(None)));
        sound.event(&device(true, false));
        assert!(
            sound.stream.is_none(),
            "the next PCM opens the output again"
        );
        assert_eq!(sound.host_audio().output, "unopened");
    }

    #[test]
    fn a_guest_gap_restarts_from_silence_without_the_old_tail() {
        let mut sound = Sound::default();
        let batch = AudioBatch {
            clock_hz: host::OUTPUT_RATE,
            clocks_per_sample: 1,
            samples: vec![[1_000, 1_000]; 8],
            incomplete: false,
        };
        let mut output = Vec::new();
        sound.resampler.process(&batch, 1.0, &mut output);
        sound.guest_silent();
        output.clear();
        let after = AudioBatch {
            samples: vec![[2_000, 2_000]; 4],
            ..batch
        };
        sound.resampler.process(&after, 1.0, &mut output);
        // Two frames of resampler delay, now silence rather than 1,000s.
        assert_eq!(output, [[0, 0], [0, 0], [2_000, 2_000], [2_000, 2_000]]);
    }
}
