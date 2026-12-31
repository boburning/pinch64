// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    End, Game,
    confirmation::{Confirmation, Decision, Wake},
    lifecycle::{Event, Lifecycle},
    pictures::{Picture, Pictures, Ready},
    platform::Platform,
    worker::{Mounted, Worker},
};
use crate::window::GameWindow;
use ndk::trace::{Section, is_trace_enabled};
use pinch64_host::{Pacer, pace_for};
use slint::android::AndroidApp;
use slint::android::android_activity::{MainEvent, PollEvent};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Weak};
use std::cell::{Cell, OnceCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

enum Command {
    Active(bool),
    Choose { shortcut: bool },
    Button(u16, bool),
    End,
    Quit,
}

pub(super) fn trace(name: &str) -> Option<Section> {
    if is_trace_enabled() {
        Section::new(name).ok()
    } else {
        None
    }
}

impl Command {
    // One Slint producer and one worker. Pair the two streams in FIFO
    // order in a complete app trace. Never include keys or file details.
    fn section(&self, phase: &str) -> Option<Section> {
        if !is_trace_enabled() {
            return None;
        }
        let kind = match self {
            Self::Active(true) => "resume",
            Self::Active(false) => "suspend",
            Self::Choose { .. } => "choose",
            Self::Button(..) => "button",
            Self::End => "end",
            Self::Quit => "quit",
        };
        Section::new(&format!("Pinch64.{phase}.{kind}")).ok()
    }

    fn post(self, sender: &mpsc::Sender<Self>) {
        let _post = self.section("post");
        let _ = sender.send(self);
    }
}

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    if let Err(e) = run(app) {
        eprintln!("Pinch64: cannot run the Android player: {e}");
    }
}

fn run(app: AndroidApp) -> Result<(), Box<dyn std::error::Error>> {
    let platform = Arc::new(Platform::new(&app)?);
    let root = app.internal_data_path().ok_or("no app storage")?;
    let (sender, requests) = mpsc::channel();
    let events = sender.clone();
    let lifecycle = Cell::new(Lifecycle::default());
    // Install the listener before creating the window, without keeping it alive.
    let view = Rc::new(OnceCell::new());
    let listener_view = view.clone();
    let activity = Arc::downgrade(&platform);
    slint::android::init_with_event_listener(app, move |event| {
        let PollEvent::Main(event) = event else {
            return;
        };
        let event = match event {
            MainEvent::Resume { .. } => Event::Resume {
                focused: activity
                    .upgrade()
                    .is_some_and(|p| p.focused_on_resume().unwrap_or(false)),
            },
            MainEvent::Pause | MainEvent::Stop | MainEvent::Destroy => Event::Pause,
            MainEvent::GainedFocus => Event::Focus(true),
            MainEvent::LostFocus => Event::Focus(false),
            MainEvent::InitWindow { .. } => Event::Surface(true),
            MainEvent::TerminateWindow { .. } => Event::Surface(false),
            _ => return,
        };
        let mut window = lifecycle.get();
        window.dispatch(event, listener_view.get(), |active| {
            Command::Active(active).post(&events);
        });
        lifecycle.set(window);
        let Lifecycle {
            resumed,
            focused,
            surface,
        } = window;
        eprintln!("Pinch64: resumed={resumed} focus={focused} surface={surface}");
    })?;

    let ui = GameWindow::new()?;
    view.get_or_init(|| ui.as_weak());
    let actions = sender.clone();
    let view = ui.as_weak();
    ui.on_open_game(move |shortcut| {
        if let Some(view) = view.upgrade() {
            view.set_busy(true);
            view.set_message(if shortcut {
                "Checking file shortcut.".into()
            } else {
                "Choose a cartridge file.".into()
            });
            Command::Choose { shortcut }.post(&actions);
        }
    });
    let actions = sender.clone();
    let view = ui.as_weak();
    ui.on_end_game(move || {
        if let Some(view) = view.upgrade() {
            view.set_busy(true);
            Command::End.post(&actions);
        }
    });
    let actions = sender.clone();
    ui.on_button(move |mask, down| {
        Command::Button(mask as u16, down).post(&actions);
    });

    let view = ui.as_weak();
    // Leave the incoming connection in its slot until the new window
    // exists. The Activity retires it if initialization failed.
    let worker = match platform.previous_player()? {
        Some(worker) => {
            ui.set_playing(true);
            ui.set_busy(true);
            worker
        }
        None => Worker::start()?,
    };
    let activity = platform.clone();
    let detached = worker.attach(move |mounted| play(root, activity, view, requests, mounted))?;
    let result = ui.run();
    Command::Quit.post(&sender);
    let _join = trace("Pinch64.join");
    let retiring = if detached.recv()? {
        platform.retain_player(worker)?
    } else {
        Some(worker)
    };
    if let Some(worker) = retiring {
        worker.join()?;
    }
    result?;
    Ok(())
}

fn status(view: &Weak<GameWindow>, playing: bool, message: String) {
    let _ = view.upgrade_in_event_loop(move |ui| {
        ui.set_message(message.into());
        ui.set_playing(playing);
        ui.set_busy(false);
        if !playing {
            ui.set_frame(Image::default());
        }
    });
}

// Take only owned pixels. A queued wake for a closed game finds an empty
// slot, even if another game is already playing in the same window.
fn present(view: &Weak<GameWindow>, ready: Ready) -> bool {
    view.upgrade_in_event_loop(move |ui| {
        let Some(picture) = ready.take() else {
            return;
        };
        let image = match picture {
            Picture::Clear => Image::default(),
            Picture::Pixels(frame) => {
                let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(frame.width, frame.height);
                for (out, [r, g, b, _]) in buffer.make_mut_slice().iter_mut().zip(frame.rgba) {
                    *out = Rgba8Pixel::new(r, g, b, 255);
                }
                Image::from_rgba8(buffer)
            }
        };
        ui.set_frame(image);
        ready.submitted();
    })
    .is_ok()
}

// Debug evidence for an uninterrupted foreground interval. Setting an
// image on Slint does not tell us when Android presented a buffer.
struct Interval {
    since: Instant,
    ticks: u64,
    requests: u64,
    fields: u64,
    pcm: usize,
    queued: usize,
    work: Duration,
    longest: Duration,
}

impl Interval {
    fn new(since: Instant, ticks: u64) -> Self {
        Self {
            since,
            ticks,
            requests: 0,
            fields: 0,
            pcm: 0,
            queued: 0,
            work: Duration::ZERO,
            longest: Duration::ZERO,
        }
    }

    fn finish(&mut self, began: Instant, now: Instant, end: u64, pictures: &Pictures) {
        let cost = now.duration_since(began);
        self.work += cost;
        self.longest = self.longest.max(cost);
        let elapsed = now.duration_since(self.since);
        if elapsed >= Duration::from_secs(3) {
            let (scanouts, submitted) = pictures.take_counts();
            eprintln!(
                concat!(
                    "Pinch64: wall_ms={} ticks={}..{} requests={} fields={} scanouts={} ",
                    "submitted={} pcm={} queued={} work_us={} longest_us={}"
                ),
                elapsed.as_millis(),
                self.ticks,
                end,
                self.requests,
                self.fields,
                scanouts,
                submitted,
                self.pcm,
                self.queued,
                self.work.as_micros(),
                self.longest.as_micros()
            );
            *self = Self::new(now, end);
        }
    }
}

fn play(
    root: PathBuf,
    platform: Arc<Platform>,
    view: Weak<GameWindow>,
    requests: Receiver<Command>,
    mounted: Option<Mounted>,
) -> Option<Mounted> {
    let (mut game, mut stopped) = if let Some(mut current) = mounted {
        let window = view.clone();
        current.attach(move |ready| present(&window, ready));
        eprintln!(
            "Pinch64: reattached ticks={} stopped={}",
            current.game.ticks(),
            current.stopped.is_some()
        );
        status(&view, true, current.stopped.clone().unwrap_or_default());
        (Some(current.game), current.stopped)
    } else {
        (None, None)
    };
    let mut choosing = false;
    let mut confirming = None;
    let mut active = false;
    let mut sound = false;
    let mut pacer = Pacer::new(60.0);
    let mut deadline = Instant::now();
    let mut interval = None;
    loop {
        // Check commands even when every deadline is overdue.
        let waiting = choosing || confirming.is_some();
        let request = if active && (waiting || (game.is_some() && stopped.is_none())) {
            let wait = if waiting {
                Duration::from_millis(80)
            } else {
                deadline.saturating_duration_since(Instant::now())
            };
            requests.recv_timeout(wait)
        } else {
            requests.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        let _handle = request.as_ref().ok().and_then(|cmd| cmd.section("handle"));
        let wake = match request {
            Ok(Command::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(Command::Active(value)) => {
                active = value;
                if !active {
                    if let Some(game) = &mut game {
                        let _pause = trace("Pinch64.pause");
                        game.pause();
                        eprintln!("Pinch64: suspended ticks={}", game.ticks());
                    }
                    let _ = platform.stop_sound();
                    sound = false;
                    interval = None;
                    continue;
                }
                if game.is_none() || choosing || (stopped.is_some() && confirming.is_none()) {
                    continue;
                }
                Wake::Resume
            }
            Ok(Command::Button(mask, down)) => {
                if !active || choosing {
                    continue;
                }
                if confirming.is_none() {
                    if stopped.is_none()
                        && let Some(game) = &mut game
                    {
                        game.button(mask, down);
                    }
                    continue;
                }
                Wake::Button(mask, down)
            }
            Ok(Command::Choose { shortcut }) => {
                if !choosing && game.is_none() {
                    choosing = platform.choose(shortcut).unwrap_or(false);
                    if !choosing {
                        status(&view, false, "Could not open the picker.".into());
                    }
                }
                continue;
            }
            Ok(Command::End) => {
                let Some(current) = &mut game else { continue };
                if waiting {
                    continue;
                }
                let end = {
                    let _prepare = trace("Pinch64.prepareEnd");
                    current.prepare_end()
                };
                if matches!(end, Ok(End::Writing)) {
                    // Do not spin the machine to complete a pending operation.
                    // Keep the same mount and continue at its normal pace.
                    if stopped.is_some() && active {
                        sound = platform.start_sound().unwrap_or(false);
                        deadline = Instant::now();
                        pacer = Pacer::new(60.0);
                        interval = None;
                    }
                    stopped = None;
                    status(
                        &view,
                        true,
                        "The game is writing a save. Try End game again shortly.".into(),
                    );
                    continue;
                }
                current.pause();
                let _ = platform.stop_sound();
                sound = false;
                interval = None;
                match end {
                    Ok(state) => {
                        if platform.confirm_end(state != End::Ready).is_ok() {
                            confirming = Some(Confirmation::new(state));
                        } else {
                            let error = "Could not confirm. Retry End game.".to_owned();
                            stopped = Some(error.clone());
                            status(&view, true, error);
                        }
                    }
                    Err(error) => {
                        stopped = Some(error.clone());
                        status(&view, true, error);
                    }
                }
                continue;
            }
            Err(RecvTimeoutError::Timeout) if confirming.is_some() => Wake::Timeout,
            Err(RecvTimeoutError::Timeout) if choosing => {
                let choice = match platform.selection() {
                    Ok(None) => continue,
                    Ok(Some(choice)) => choice,
                    Err(_) => Err("Could not receive the game.".into()),
                };
                choosing = false;
                let _open = trace("Pinch64.open");
                let window = view.clone();
                match choice.and_then(|bytes| {
                    Game::open_with(&root, bytes, move |ready| present(&window, ready))
                }) {
                    Err(error) => {
                        eprintln!("Pinch64: {error}");
                        status(&view, false, error);
                        continue;
                    }
                    Ok(new) => {
                        if let Some(device) = new.session.renderer_device() {
                            eprintln!(
                                "Pinch64: {:?}, compiled RSP {}, {device} {}",
                                new.session.requested_engine(),
                                new.session.native_rsp(),
                                device.profile
                            );
                        }
                        game = Some(new);
                    }
                }
                Wake::Timeout
            }
            Err(RecvTimeoutError::Timeout) => {
                let _request = trace("Pinch64.request");
                let game = game.as_mut().unwrap();
                let start = game.ticks();
                let began = Instant::now();
                let field = match game.run() {
                    Ok(field) => field,
                    Err(error) => {
                        stopped = Some(error.clone());
                        game.pause();
                        sound = false;
                        let _ = platform.stop_sound();
                        status(&view, true, error);
                        continue;
                    }
                };
                let stats = interval.get_or_insert_with(|| Interval::new(began, start));
                stats.requests += 1;
                stats.fields += u64::from(field);
                stats.pcm += game.pcm.len();
                if sound && !game.pcm.is_empty() {
                    let _play = trace("Pinch64.play");
                    match platform.play(&game.pcm) {
                        Ok(n) if n >= 0 => stats.queued += n as usize / 2,
                        _ => {
                            let _ = platform.stop_sound();
                            sound = false;
                            status(
                                &view,
                                true,
                                "Audio stopped. Return to the app to retry.".into(),
                            );
                        }
                    }
                }
                let end = game.ticks();
                let now = Instant::now();
                stats.finish(began, now, end, &game.pictures);
                deadline = now + pacer.advance_at(pace_for(end - start), now).delay;
                continue;
            }
        };
        if let Some(mut dialog) = confirming.take() {
            let current = game.as_mut().unwrap();
            match dialog.poll(current, wake, platform.end_decision().ok()) {
                Ok(Decision::Pending) => {
                    confirming = Some(dialog);
                    continue;
                }
                Err(error) => {
                    stopped = Some(error.clone());
                    status(&view, true, error);
                    continue;
                }
                Ok(Decision::Close(requested)) => {
                    let _retire = trace("Pinch64.retire");
                    stopped = None;
                    let (engine, calls) = current.execution_at_end();
                    eprintln!(
                        "Pinch64: closed ticks={} engine={engine:?} rsp_segment_calls={calls}",
                        current.ticks()
                    );
                    let eligible = requested == End::Ready
                        && current.saw_field
                        && current.session.halted().is_none()
                        && !current.pictures.failed();
                    let _ = platform.game_closed(eligible);
                    game = None;
                    status(&view, false, "Game closed.".into());
                    continue;
                }
                Ok(Decision::Resume) => stopped = None,
            }
        }
        sound = platform.start_sound().unwrap_or(false);
        status(
            &view,
            true,
            if sound {
                String::new()
            } else {
                "Audio unavailable. Return to the app to retry.".into()
            },
        );
        pacer = Pacer::new(60.0);
        deadline = Instant::now();
        let current = game.as_ref().unwrap();
        let ticks = current.ticks();
        eprintln!("Pinch64: playing={active} ticks={ticks} audio={sound}");
        current.pictures.take_counts();
        interval = Some(Interval::new(deadline, ticks));
    }
    let _ = platform.stop_sound();
    let mut game = game?;
    if let Some(mut dialog) = confirming {
        // A retired Activity's dialog cannot authorize End in a new window.
        stopped = dialog.poll(&mut game, Wake::Timeout, Some(-1)).err();
    }
    Some(Mounted { game, stopped })
}
