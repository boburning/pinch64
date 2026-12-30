// SPDX-License-Identifier: GPL-3.0-or-later

//! A private reader per open game. Only the pending scanout crosses from
//! the cartridge worker. Only owned pixels cross to the window.

use pinch64_host::{PendingScanout, RdpError, Scanout};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

#[cfg(test)]
mod tests;

const UNAVAILABLE: &str = "Could not display the game picture.";

pub(super) enum Picture {
    Clear,
    Pixels(Scanout),
}

#[derive(Default)]
struct Slot {
    generation: u64,
    // A nonempty slot already has a wake on its way to the UI.
    next: Option<Picture>,
    scanouts: u64,
    submitted: u64,
}

#[derive(Clone, Default)]
pub(super) struct Ready(Arc<Mutex<Slot>>);

impl Ready {
    pub(super) fn take(&self) -> Option<Picture> {
        self.0.lock().unwrap().next.take()
    }

    pub(super) fn submitted(&self) {
        self.0.lock().unwrap().submitted += 1;
    }
}

enum Job {
    Field(u64, Option<PendingScanout>),
    Drain,
}

pub(super) struct Pictures {
    ready: Ready,
    reader: Option<(SyncSender<Job>, JoinHandle<()>)>,
    failed: bool,
}

impl Pictures {
    pub(super) fn start(wake: impl Fn(Ready) -> bool + Send + 'static) -> std::io::Result<Self> {
        Self::spawn(wake, |frame| {
            #[cfg(target_os = "android")]
            let _read = super::android::trace("Pinch64.readPicture");
            frame.finish()
        })
    }

    fn spawn(
        wake: impl Fn(Ready) -> bool + Send + 'static,
        read: impl Fn(PendingScanout) -> Result<Scanout, RdpError> + Send + 'static,
    ) -> std::io::Result<Self> {
        // No queue. The next field can run while the last picture is
        // being read. Its handoff waits for the reader, never for Slint.
        let (send, jobs) = sync_channel(0);
        let ready = Ready::default();
        let output = ready.clone();
        let thread = thread::Builder::new()
            .name("picture-reader".into())
            .spawn(move || {
                while let Ok(job) = jobs.recv() {
                    let Job::Field(generation, frame) = job else {
                        continue;
                    };
                    let picture = match frame.map(&read).transpose() {
                        Ok(Some(frame)) if !frame.rgba.is_empty() => Picture::Pixels(frame),
                        Ok(_) => Picture::Clear,
                        Err(error) => {
                            eprintln!("Pinch64: could not read picture: {error}");
                            break;
                        }
                    };
                    {
                        let mut slot = output.0.lock().unwrap();
                        if generation != slot.generation {
                            continue;
                        }
                        slot.scanouts += u64::from(matches!(picture, Picture::Pixels(_)));
                        if slot.next.replace(picture).is_some() {
                            continue;
                        }
                    }
                    if !wake(output.clone()) {
                        output.0.lock().unwrap().next = None;
                        break;
                    }
                }
            })?;
        Ok(Self {
            ready,
            reader: Some((send, thread)),
            failed: false,
        })
    }

    pub(super) fn submit(&mut self, picture: Option<PendingScanout>) -> Result<(), String> {
        #[cfg(target_os = "android")]
        let _handoff = super::android::trace("Pinch64.handOffPicture");
        let generation = {
            let mut slot = self.ready.0.lock().unwrap();
            if picture.is_none() {
                // The VI is already known to be dark. Revoke an older
                // read and replace any pixels waiting for a UI wake.
                slot.generation += 1;
                if slot.next.is_some() {
                    slot.next = Some(Picture::Clear);
                    return Ok(());
                }
            }
            slot.generation
        };
        self.send(Job::Field(generation, picture))
    }

    pub(super) fn drain(&mut self) {
        // The rendezvous succeeds only after all earlier reads and
        // notifications completed. A disconnected reader stays failed.
        if self.reader.is_some() {
            let _ = self.send(Job::Drain);
        }
    }

    pub(super) fn detach(&mut self) {
        // Resolve any late read error before dropping the wake target.
        self.drain();
        self.retire();
    }

    pub(super) fn attach(
        &mut self,
        wake: impl Fn(Ready) -> bool + Send + 'static,
    ) -> Result<(), String> {
        assert!(self.reader.is_none());
        self.check()?;
        *self = Self::start(wake).map_err(|_| {
            self.failed = true;
            UNAVAILABLE.to_owned()
        })?;
        Ok(())
    }

    pub(super) fn take_counts(&self) -> (u64, u64) {
        let mut slot = self.ready.0.lock().unwrap();
        (
            std::mem::take(&mut slot.scanouts),
            std::mem::take(&mut slot.submitted),
        )
    }

    pub(super) fn failed(&self) -> bool {
        self.failed
            || self
                .reader
                .as_ref()
                .is_some_and(|(_, thread)| thread.is_finished())
    }

    pub(super) fn check(&self) -> Result<(), String> {
        if self.failed() {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn latest(&mut self) -> Option<Picture> {
        self.drain();
        assert!(!self.failed());
        self.ready.take()
    }

    fn send(&mut self, job: Job) -> Result<(), String> {
        self.reader.as_ref().unwrap().0.send(job).map_err(|_| {
            self.failed = true;
            UNAVAILABLE.into()
        })
    }

    fn retire(&mut self) {
        let Some((send, thread)) = self.reader.take() else {
            return;
        };
        {
            let mut slot = self.ready.0.lock().unwrap();
            slot.generation += 1;
            slot.next = None;
        }
        drop(send);
        if thread.join().is_err() {
            self.failed = true;
            eprintln!("Pinch64: picture reader stopped unexpectedly");
        }
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        self.retire();
    }
}
