// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Game, platform::Platform};
use pinch64_host::{Pacer, Scanout, pace_for};
use slint::android::AndroidApp;
use slint::android::android_activity::{MainEvent, PollEvent};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Weak};
use std::cell::Cell;
use std::path::PathBuf;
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
struct Pictures(Arc<Mutex<Option<Scanout>>>);

impl Pictures {
    fn present(&self, view: &Weak<GameWindow>, frame: Scanout) {
        if self.0.lock().unwrap().replace(frame).is_some() {
            return;
        }
        let slot = self.0.clone();
        let _ = view.upgrade_in_event_loop(move |ui| {
            let Some(frame) = slot.lock().unwrap().take() else {
                return;
            };
            let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(frame.width, frame.height);
            for (out, [r, g, b, _]) in buffer.make_mut_slice().iter_mut().zip(frame.rgba) {
                *out = Rgba8Pixel::new(r, g, b, 255);
            }
            ui.set_frame(Image::from_rgba8(buffer));
        });
    }
}

fn play(root: PathBuf, platform: Platform, view: Weak<GameWindow>, requests: Receiver<Command>) {
    let mut game: Option<Game> = None;
    let mut choosing = false;
    let mut active = false;
    let mut stopped = false;
    let mut sound = false;
    let mut pictures = Pictures::default();
    let mut pacer = Pacer::new(60.0);
    let mut deadline = Instant::now();
    let mut interval = None;
    loop {
        // Check commands even when every deadline is overdue.
        let request = if active && (choosing || (game.is_some() && !stopped)) {
            let wait = if choosing {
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
                if game.is_none() || stopped {
                    continue;
                }
            }
            Ok(Command::Button(mask, down)) => {
                if active && let Some(game) = &mut game {
                    game.button(mask, down);
                }
                continue;
            }
            Ok(Command::Choose) => {
                if !choosing && game.is_none() {
                    choosing = platform.choose().is_ok();
                    if !choosing {
                        status(&view, false, "Could not open the picker.".into());
                    }
                }
                continue;
            }
            Ok(Command::End) => {
                let Some(current) = &mut game else { continue };
                current.pause();
                let _ = platform.stop_sound();
                sound = false;
                match current.save(true) {
                    Ok(()) => {
                        game = None;
                        pictures = Pictures::default();
                        stopped = false;
                        status(&view, false, "Game closed.".into());
                    }
                    Err(error) => {
                        stopped = true;
                        status(&view, true, error);
                    }
                }
                continue;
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
                let frame = match game.run() {
                    Ok(frame) => frame,
                    Err(error) => {
                        stopped = true;
                        let _ = platform.stop_sound();
                        status(&view, true, error);
                        continue;
                    }
                };
                let (since, ticks, requests, frames, samples, written) =
                    interval.get_or_insert((Instant::now(), start, 0u64, 0u64, 0usize, 0usize));
                *requests += 1;
                if let Some(frame) = frame {
                    *frames += 1;
                    pictures.present(&view, frame);
                }
                *samples += game.pcm.len();
                if sound && !game.pcm.is_empty() {
                    match platform.play(&game.pcm) {
                        Ok(n) if n >= 0 => *written += n as usize / 2,
                        _ => {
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
                if now.duration_since(*since) >= Duration::from_secs(3) {
                    eprintln!(
                        "Pinch64: wall_ms={} ticks={}..{end} requests={requests} scanouts={frames} pcm={samples} queued={written}",
                        now.duration_since(*since).as_millis(),
                        *ticks
                    );
                    interval = Some((now, end, 0, 0, 0, 0));
                }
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
        interval = Some((deadline, game.as_ref().unwrap().ticks(), 0, 0, 0, 0));
    }
    let _ = platform.stop_sound();
    if let Some(game) = &mut game
        && game.save(true).is_err()
    {
        eprintln!("Pinch64: could not confirm cartridge progress at activity destruction");
    }
}
