// SPDX-License-Identifier: GPL-3.0-or-later

//! The cartridge, renderer and progress locks stay on one thread. A new
//! NativeActivity can supply a new command stream and window on that thread.

use super::{End, Game, Ready};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

pub(super) struct Mounted {
    pub game: Game,
    pub stopped: Option<String>,
}

impl Mounted {
    fn detach(&mut self) {
        self.game.pause();
        self.game.session.finish_drawing();
        self.game.pictures.detach();
    }

    pub fn attach(&mut self, wake: impl Fn(Ready) -> bool + Send + 'static) {
        if let Err(error) = self.game.pictures.attach(wake) {
            self.stopped.get_or_insert(error);
        }
    }
}

type Window = Box<dyn FnOnce(Option<Mounted>) -> Option<Mounted> + Send>;

pub(super) struct Worker {
    windows: Sender<(Window, Sender<bool>)>,
    thread: JoinHandle<()>,
}

impl Worker {
    pub fn start() -> std::io::Result<Self> {
        let (windows, incoming) = mpsc::channel::<(Window, Sender<bool>)>();
        let thread = thread::Builder::new()
            .name("cartridge".into())
            .spawn(move || {
                let mut mounted = None;
                for (window, detached) in incoming {
                    mounted = window(mounted);
                    if let Some(current) = &mut mounted {
                        current.detach();
                    }
                    // The worker has released its references to the old
                    // Activity, command stream and picture wake target.
                    let _ = detached.send(mounted.is_some());
                }
                if let Some(mut current) = mounted
                    && !matches!(current.game.prepare_end(), Ok(End::Ready))
                {
                    eprintln!("Pinch64: could not confirm game progress at activity destruction");
                }
            })?;
        Ok(Self { windows, thread })
    }

    pub fn attach(
        &self,
        window: impl FnOnce(Option<Mounted>) -> Option<Mounted> + Send + 'static,
    ) -> Result<Receiver<bool>, &'static str> {
        let (detached, reply) = mpsc::channel();
        self.windows
            .send((Box::new(window), detached))
            .map_err(|_| "cartridge worker stopped")?;
        Ok(reply)
    }

    pub fn join(self) -> Result<(), &'static str> {
        drop(self.windows);
        self.thread.join().map_err(|_| "cartridge worker stopped")
    }
}
