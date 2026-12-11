// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use pinch64_core::ControllerState;
use pinch64_desktop::{Pacer, gamepad, input, pace_for};
use pinch64_host::{CartridgeField, CartridgeSession, Renderer};
use sdl3::keyboard::Scancode;
use sdl3::{EventPump, Sdl};

use crate::FrameReady;
use crate::audio::{AudioBuffer, DeviceOutput, Mixer};
use crate::progress::Progress;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[repr(u32)]
enum Phase {
    #[default]
    Home,
    Playing,
    Paused,
    Interrupted,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[repr(u32)]
enum Pending {
    #[default]
    None,
    Opening,
    Pausing,
    Resuming,
    Returning,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Problem {
    #[default]
    None,
    ReadGame,
    Boot,
    Renderer,
    GameStopped,
    ReadSave,
    WriteSave,
    GameInUse,
    Worker,
}

#[repr(C)]
pub(crate) struct View {
    phase: u32,
    pending: u32,
    problem: u32,
    save_blocked: bool,
    audio_unavailable: bool,
    frame_changed: bool,
    fields: u64,
    guest_ticks: u64,
    width: u32,
    height: u32,
    rgba: *const u8,
}

pub(crate) enum Action {
    Open(PathBuf, PathBuf),
    Pause,
    Resume,
    Return,
}

type Ports = [Option<ControllerState>; gamepad::PORTS];

fn release_controls(ports: &mut Ports) {
    // A focus change releases controls without unplugging their guest ports.
    for controller in ports.iter_mut().flatten() {
        *controller = ControllerState::default();
    }
}

struct Frame {
    width: u32,
    height: u32,
    pixels: Vec<[u8; 4]>,
}

#[derive(Default)]
struct Output {
    phase: Phase,
    pending: Pending,
    problem: Problem,
    save_blocked: bool,
    fields: u64,
    guest_ticks: u64,
    frame: Option<Frame>,
    frame_changed: bool,
}

#[derive(Default)]
struct Exchange {
    output: Mutex<Output>,
    ports: Mutex<Ports>,
    audio: Arc<AudioBuffer>,
}

/// The handle stays on the Qt GUI thread. The emulated machine, renderer and
/// save owner are constructed, used and dropped on the worker thread.
pub(crate) struct Player {
    exchange: Arc<Exchange>,
    requests: Option<Sender<Action>>,
    worker: Option<JoinHandle<()>>,
    sdl: Option<DesktopIo>,
    keys: u32,
    input_active: bool,
}

impl Player {
    pub(crate) fn new(frame_ready: FrameReady) -> std::io::Result<Self> {
        let exchange = Arc::new(Exchange::default());
        let (send, requests) = mpsc::channel();
        let worker_exchange = Arc::clone(&exchange);
        let worker = thread::Builder::new()
            .name("pinch64-session".into())
            .spawn(move || run(&worker_exchange, &requests, &frame_ready))?;
        Ok(Self {
            exchange,
            requests: Some(send),
            worker: Some(worker),
            sdl: None,
            keys: 0,
            input_active: false,
        })
    }

    pub(crate) fn request(&mut self, action: Action) -> bool {
        let mut output = self.exchange.output.lock().unwrap();
        if output.pending != Pending::None {
            return false;
        }
        let pending = match (&action, output.phase) {
            (Action::Open(..), Phase::Home) => Pending::Opening,
            (Action::Pause, Phase::Playing) => Pending::Pausing,
            (Action::Resume, Phase::Paused) => Pending::Resuming,
            (Action::Return, Phase::Playing | Phase::Paused | Phase::Interrupted) => {
                Pending::Returning
            }
            _ => return false,
        };
        if self.requests.as_ref().unwrap().send(action).is_err() {
            output.problem = Problem::Worker;
            return false;
        }
        output.pending = pending;
        drop(output);
        if pending == Pending::Opening && self.sdl.is_none() {
            self.sdl = DesktopIo::new(Arc::clone(&self.exchange.audio))
                .inspect_err(|error| eprintln!("desktop input/audio: {error}"))
                .ok();
        }
        self.set_keys(0, false);
        true
    }

    pub(crate) fn set_keys(&mut self, keys: u32, active: bool) {
        self.keys = keys;
        self.input_active = active;
        if !active {
            release_controls(&mut self.exchange.ports.lock().unwrap());
        }
    }

    pub(crate) fn poll(&mut self, service_io: bool, receive: impl FnOnce(&View)) {
        let (mut view, frame) = {
            let mut output = self.exchange.output.lock().unwrap();
            if self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
                *output = Output {
                    problem: Problem::Worker,
                    ..Output::default()
                };
            }
            let frame = output.frame.take();
            (
                View {
                    phase: output.phase as u32,
                    pending: output.pending as u32,
                    problem: output.problem as u32,
                    save_blocked: output.save_blocked,
                    audio_unavailable: false,
                    frame_changed: std::mem::take(&mut output.frame_changed),
                    fields: output.fields,
                    guest_ticks: output.guest_ticks,
                    width: frame.as_ref().map_or(0, |frame| frame.width),
                    height: frame.as_ref().map_or(0, |frame| frame.height),
                    rgba: frame
                        .as_ref()
                        .map_or(std::ptr::null(), |frame| frame.pixels.as_ptr().cast()),
                },
                frame,
            )
        };
        let playing = view.phase == Phase::Playing as u32 && view.pending == Pending::None as u32;
        if service_io {
            let active = playing && self.input_active;
            let mut ports = self.sdl.as_mut().map(DesktopIo::pump).unwrap_or_default();
            if active {
                let keyboard = input::controller(|key| {
                    KEY_ORDER
                        .iter()
                        .position(|&candidate| candidate == key)
                        .is_some_and(|index| self.keys & (1 << index) != 0)
                });
                ports[0] = Some(gamepad::combine(keyboard, ports[0]));
            } else {
                release_controls(&mut ports);
            }
            *self.exchange.ports.lock().unwrap() = ports;
        }

        view.audio_unavailable = playing && !self.exchange.audio.available();
        receive(&view);
        drop(frame);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        drop(self.requests.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

// Order agrees with the Qt key adapter. SDL keyboard policy (opposing stick
// directions and guest button assignment) stays in the shared Rust mapper.
const KEY_ORDER: [Scancode; 19] = [
    Scancode::Left,
    Scancode::Right,
    Scancode::Down,
    Scancode::Up,
    Scancode::T,
    Scancode::G,
    Scancode::F,
    Scancode::H,
    Scancode::X,
    Scancode::C,
    Scancode::A,
    Scancode::S,
    Scancode::Z,
    Scancode::I,
    Scancode::K,
    Scancode::J,
    Scancode::L,
    Scancode::Return,
    Scancode::KpEnter,
];

struct DesktopIo {
    audio: Option<DeviceOutput>,
    gamepads: Option<gamepad::Gamepads>,
    events: EventPump,
    _sdl: Sdl,
}

impl DesktopIo {
    fn new(buffer: Arc<AudioBuffer>) -> Result<Self, String> {
        let sdl = sdl3::init().map_err(|error| error.to_string())?;
        let events = sdl.event_pump().map_err(|error| error.to_string())?;
        let audio = sdl
            .audio()
            .inspect_err(|error| eprintln!("audio: {error}"))
            .ok();
        let gamepads = sdl
            .gamepad()
            .inspect_err(|error| eprintln!("gamepads: {error}"))
            .ok();
        Ok(Self {
            audio: audio.map(|subsystem| DeviceOutput::new(subsystem, buffer)),
            gamepads: gamepads.map(gamepad::Gamepads::new),
            events,
            _sdl: sdl,
        })
    }

    fn pump(&mut self) -> Ports {
        for event in self.events.poll_iter() {
            if let Some(audio) = &mut self.audio {
                audio.event(&event);
            }
            if let Some(gamepads) = &mut self.gamepads {
                gamepads.event(&event);
            }
        }
        self.gamepads
            .as_ref()
            .map(gamepad::Gamepads::states)
            .unwrap_or_default()
    }
}

struct Active {
    session: CartridgeSession,
    progress: Option<Progress>,
    pacer: Pacer,
    save_blocked: bool,
    mixer: Mixer,
}

impl Active {
    fn open(game: &Path, profile: &Path) -> Result<Self, Problem> {
        let (mut session, progress) = Progress::boot(game, profile)?;
        let renderer = Renderer::new().map_err(|error| {
            eprintln!("start renderer: {error}");
            Problem::Renderer
        })?;
        if !session.attach_renderer(renderer) {
            return Err(Problem::Renderer);
        }
        Ok(Self {
            session,
            progress,
            pacer: Pacer::new(60.0),
            save_blocked: false,
            mixer: Mixer::default(),
        })
    }

    fn sync_save(&mut self) -> bool {
        let Some(progress) = &mut self.progress else {
            return true;
        };
        let result = progress.sync(&self.session);
        if let Err(error) = &result
            && !self.save_blocked
        {
            eprintln!("write game progress: {error}");
        }
        self.save_blocked = result.is_err();
        !self.save_blocked
    }

    fn step(&mut self, exchange: &Exchange, frame_ready: &FrameReady) -> Duration {
        let [first, a, b, c] = *exchange.ports.lock().unwrap();
        let before = self.session.machine().observe_cpu().time.ticks();
        let outcome = self
            .session
            .run_field_with_controllers(first.unwrap_or_default(), [a, b, c]);
        let ticks = self.session.machine().observe_cpu().time.ticks();
        self.sync_save();
        let batches = self.session.take_audio();
        if matches!(outcome, CartridgeField::Halted(_)) {
            self.mixer.clear(&exchange.audio);
        } else {
            self.mixer.deliver(&exchange.audio, &batches);
        }
        let delivered_field = outcome == CartridgeField::Field;
        let frame = if delivered_field {
            self.session
                .frame()
                .filter(|frame| frame.width > 0 && frame.height > 0)
                .map(|frame| Frame {
                    width: frame.width,
                    height: frame.height,
                    pixels: frame.rgba.clone(),
                })
        } else {
            None
        };
        let mut output = exchange.output.lock().unwrap();
        output.guest_ticks = ticks;
        output.save_blocked = self.save_blocked;
        match outcome {
            CartridgeField::Halted(halt) => {
                eprintln!("session stopped: {halt:?}");
                output.phase = Phase::Interrupted;
                output.problem = Problem::GameStopped;
            }
            CartridgeField::Field => {
                output.fields += 1;
                output.frame = frame;
                output.frame_changed = true;
            }
            CartridgeField::NoField => {}
        }
        drop(output);
        if delivered_field {
            frame_ready.notify();
        }
        self.pacer.next_delay(pace_for(ticks - before))
    }
}

fn run(exchange: &Exchange, requests: &Receiver<Action>, frame_ready: &FrameReady) {
    let mut active: Option<Active> = None;
    let mut deadline = Instant::now();
    loop {
        let phase = exchange.output.lock().unwrap().phase;
        let action = if phase == Phase::Playing {
            // A control already waiting always takes precedence over stepping.
            match requests.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(action) => Some(action),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match requests.recv() {
                Ok(action) => Some(action),
                Err(_) => break,
            }
        };
        let Some(action) = action else {
            if let Some(active) = &mut active {
                let delay = active.step(exchange, frame_ready);
                deadline = Instant::now() + delay;
            }
            continue;
        };
        match action {
            Action::Open(game, profile) => {
                let result = Active::open(&game, &profile);
                let mut output = exchange.output.lock().unwrap();
                *output = Output::default();
                match result {
                    Ok(session) => {
                        active = Some(session);
                        deadline = Instant::now();
                        output.phase = Phase::Playing;
                    }
                    Err(problem) => output.problem = problem,
                }
            }
            Action::Pause => {
                if let Some(active) = &mut active {
                    active.mixer.clear(&exchange.audio);
                }
                let mut output = exchange.output.lock().unwrap();
                if output.phase == Phase::Playing {
                    output.phase = Phase::Paused;
                }
                output.pending = Pending::None;
            }
            Action::Resume => {
                if let Some(active) = &mut active {
                    active.pacer = Pacer::new(60.0);
                }
                deadline = Instant::now();
                let mut output = exchange.output.lock().unwrap();
                output.phase = Phase::Playing;
                output.problem = Problem::None;
                output.pending = Pending::None;
            }
            Action::Return => {
                // Stop at a guest boundary and keep the session if saving fails.
                let saved = active.as_mut().is_none_or(|active| {
                    active.mixer.clear(&exchange.audio);
                    active.sync_save()
                });
                if saved {
                    drop(active.take());
                    *exchange.output.lock().unwrap() = Output::default();
                } else {
                    let mut output = exchange.output.lock().unwrap();
                    if output.phase == Phase::Playing {
                        output.phase = Phase::Paused;
                    }
                    output.problem = Problem::WriteSave;
                    output.save_blocked = true;
                    output.pending = Pending::None;
                }
            }
        }
    }
    if let Some(mut active) = active
        && !active.sync_save()
    {
        eprintln!("game progress was not written before shutdown");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releasing_controls_preserves_connected_ports() {
        let held = ControllerState {
            buttons: 0x8000,
            x: 20,
            y: -10,
        };
        let neutral = Some(ControllerState::default());
        let mut ports = [Some(held), None, Some(held), None];

        release_controls(&mut ports);

        assert_eq!(ports, [neutral, None, neutral, None]);
    }
}
