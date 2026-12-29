// SPDX-License-Identifier: GPL-3.0-or-later

use super::{End, Game, platform::Platform};
use pinch64_host::{Pacer, Scanout, pace_for};
use slint::android::AndroidApp;
use slint::android::android_activity::{MainEvent, PollEvent};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Weak};
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

slint::slint! {
    #[edition = "1.19"]
    export { GameWindow } from "ui/game.slint";
}

enum Command {
    Active(bool),
    Choose,
    Button(u16, bool),
    End,
    Quit,
}

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    if let Err(e) = run(app) {
        eprintln!("Pinch64: cannot run the Android player: {e}");
    }
}

fn run(app: AndroidApp) -> Result<(), Box<dyn std::error::Error>> {
    let root = app.internal_data_path().ok_or("no app storage")?;
    let platform = Platform::new(&app)?;
    let (sender, requests) = mpsc::channel();
    let events = sender.clone();
    let lifecycle = Cell::new((false, false, false));
    slint::android::init_with_event_listener(app, move |event| {
        let PollEvent::Main(event) = event else {
            return;
        };
        let (mut resumed, mut focused, mut surface) = lifecycle.get();
        let was_active = resumed && focused && surface;
        match event {
            MainEvent::Resume { .. } => resumed = true,
            MainEvent::Pause | MainEvent::Stop | MainEvent::Destroy => resumed = false,
            MainEvent::GainedFocus => focused = true,
            MainEvent::LostFocus => focused = false,
            MainEvent::InitWindow { .. } => surface = true,
            MainEvent::TerminateWindow { .. } => surface = false,
            _ => return,
        }
        lifecycle.set((resumed, focused, surface));
        let active = resumed && focused && surface;
        eprintln!("Pinch64: resumed={resumed} focus={focused} surface={surface}");
        if was_active != active {
            let _ = events.send(Command::Active(active));
        }
    })?;

    let ui = GameWindow::new()?;
    let actions = sender.clone();
    let view = ui.as_weak();
    ui.on_open_game(move || {
        if let Some(view) = view.upgrade() {
            view.set_busy(true);
            view.set_message("Choose a cartridge file.".into());
            let _ = actions.send(Command::Choose);
        }
    });
    let actions = sender.clone();
    let view = ui.as_weak();
    ui.on_end_game(move || {
        if let Some(view) = view.upgrade() {
            view.set_busy(true);
            let _ = actions.send(Command::End);
        }
    });
    let actions = sender.clone();
    ui.on_button(move |mask, down| {
        let _ = actions.send(Command::Button(mask as u16, down));
    });

    let view = ui.as_weak();
    let worker = std::thread::Builder::new()
        .name("cartridge".into())
        .spawn(move || {
            play(root, platform, view, requests);
        })?;
    let result = ui.run();
    let _ = sender.send(Command::Quit);
    worker.join().map_err(|_| "cartridge worker stopped")?;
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

// At most one queued wake and one owned image. Never let Slint or a
// replaced Android surface borrow renderer state or pace emulation.
#[derive(Default)]
struct Pictures {
    slot: Arc<Mutex<Option<Scanout>>>,
    submitted: Arc<AtomicU64>,
}

impl Pictures {
    fn present(&self, view: &Weak<GameWindow>, frame: Scanout) {
        if self.slot.lock().unwrap().replace(frame).is_some() {
            return;
        }
        let slot = self.slot.clone();
        let submitted = self.submitted.clone();
        let _ = view.upgrade_in_event_loop(move |ui| {
            let Some(frame) = slot.lock().unwrap().take() else {
                return;
            };
            let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(frame.width, frame.height);
            for (out, [r, g, b, _]) in buffer.make_mut_slice().iter_mut().zip(frame.rgba) {
                *out = Rgba8Pixel::new(r, g, b, 255);
            }
            ui.set_frame(Image::from_rgba8(buffer));
            submitted.fetch_add(1, Ordering::Relaxed);
        });
    }
}

// Debug evidence for an uninterrupted foreground interval. Setting an
// image on Slint does not tell us when Android presented a buffer.
struct Interval {
    since: Instant,
    ticks: u64,
    requests: u64,
    fields: u64,
    scanouts: u64,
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
            scanouts: 0,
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
                self.scanouts,
                pictures.submitted.swap(0, Ordering::Relaxed),
                self.pcm,
                self.queued,
                self.work.as_micros(),
                self.longest.as_micros()
            );
            *self = Self::new(now, end);
        }
    }
}

fn play(root: PathBuf, platform: Platform, view: Weak<GameWindow>, requests: Receiver<Command>) {
    let mut game: Option<Game> = None;
    let mut choosing = false;
    let mut confirming = None;
    let mut active = false;
    let mut stopped = false;
    let mut sound = false;
    let mut pictures = Pictures::default();
    let mut pacer = Pacer::new(60.0);
    let mut deadline = Instant::now();
    let mut interval = None;
    loop {
        // Check commands even when every deadline is overdue.
        let waiting = choosing || confirming.is_some();
        let request = if active && (waiting || (game.is_some() && !stopped)) {
            let wait = if waiting {
                Duration::from_millis(80)
            } else {
                deadline.saturating_duration_since(Instant::now())
            };
            requests.recv_timeout(wait)
        } else {
            requests.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match request {
            Ok(Command::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(Command::Active(value)) => {
                active = value;
                if !active {
                    if let Some(game) = &mut game {
                        game.pause();
                        eprintln!("Pinch64: suspended ticks={}", game.ticks());
                    }
                    let _ = platform.stop_sound();
                    sound = false;
                    interval = None;
                    continue;
                }
                if game.is_none() || stopped || waiting {
                    continue;
                }
            }
            Ok(Command::Button(mask, down)) => {
                if active
                    && !waiting
                    && !stopped
                    && let Some(game) = &mut game
                {
                    game.button(mask, down);
                }
                continue;
            }
            Ok(Command::Choose) => {
                if !choosing && game.is_none() {
                    choosing = platform.choose().unwrap_or(false);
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
                let end = current.prepare_end();
                if matches!(end, Ok(End::Writing)) {
                    // Do not spin the machine to complete a pending operation.
                    // Keep the same mount and continue at its normal pace.
                    if stopped && active {
                        sound = platform.start_sound().unwrap_or(false);
                        deadline = Instant::now();
                        pacer = Pacer::new(60.0);
                        interval = None;
                    }
                    stopped = false;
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
                        if platform
                            .confirm_end(state == End::HaltedWhileWriting)
                            .is_ok()
                        {
                            confirming = Some(state);
                        } else {
                            stopped = true;
                            status(&view, true, "Could not confirm. Retry End game.".into());
                        }
                    }
                    Err(error) => {
                        stopped = true;
                        status(&view, true, error);
                    }
                }
                continue;
            }
            Err(RecvTimeoutError::Timeout) if confirming.is_some() => {
                let decision = platform.end_decision().unwrap_or(-1);
                if decision == 0 {
                    continue;
                }
                let requested = confirming.take().unwrap();
                if decision == 1 {
                    // A modal dialog can outlive the original save check.
                    let current = game.as_mut().unwrap();
                    match current.prepare_end() {
                        Ok(state) if state == requested => {
                            eprintln!("Pinch64: closed ticks={}", current.ticks());
                            game = None;
                            pictures.slot.lock().unwrap().take();
                            pictures = Pictures::default();
                            stopped = false;
                            status(&view, false, "Game closed.".into());
                        }
                        result => {
                            stopped = true;
                            let message = result
                                .err()
                                .unwrap_or_else(|| "Save status changed. Retry End game.".into());
                            status(&view, true, message);
                        }
                    }
                    continue;
                }
                if stopped {
                    // Keep the error visible. A canceled confirmation never
                    // revives a halted guest or discards its mounted save.
                    let _ = view.upgrade_in_event_loop(|ui| ui.set_busy(false));
                    continue;
                }
            }
            Err(RecvTimeoutError::Timeout) if choosing => {
                let choice = match platform.selection() {
                    Ok(None) => continue,
                    Ok(Some(choice)) => choice,
                    Err(_) => Err("Could not receive the game.".into()),
                };
                choosing = false;
                match choice.and_then(|bytes| Game::open(&root, bytes)) {
                    Err(error) => {
                        eprintln!("Pinch64: {error}");
                        status(&view, false, error);
                        continue;
                    }
                    Ok(new) => {
                        if let Some(device) = new.session.renderer_device() {
                            eprintln!(
                                "Pinch64: {:?} {device} {}",
                                new.session.engine(),
                                device.profile
                            );
                        }
                        game = Some(new);
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                let game = game.as_mut().unwrap();
                let start = game.ticks();
                let began = Instant::now();
                let (field, frame) = match game.run() {
                    Ok(frame) => frame,
                    Err(error) => {
                        stopped = true;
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
                if let Some(frame) = frame {
                    stats.scanouts += 1;
                    pictures.present(&view, frame);
                }
                stats.pcm += game.pcm.len();
                if sound && !game.pcm.is_empty() {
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
                stats.finish(began, now, end, &pictures);
                deadline = now + pacer.advance_at(pace_for(end - start), now).delay;
                continue;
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
        let ticks = game.as_ref().unwrap().ticks();
        eprintln!("Pinch64: playing={active} ticks={ticks} audio={sound}");
        pictures.submitted.store(0, Ordering::Relaxed);
        interval = Some(Interval::new(deadline, ticks));
    }
    let _ = platform.stop_sound();
    if let Some(game) = &mut game
        && !matches!(game.prepare_end(), Ok(End::Ready))
    {
        eprintln!("Pinch64: could not confirm cartridge progress at activity destruction");
    }
}
