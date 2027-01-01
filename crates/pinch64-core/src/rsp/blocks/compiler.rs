// SPDX-License-Identifier: GPL-3.0-or-later

//! The thread that compiles blocks for the fast engine, one at a time and in
//! the order asked for.

use super::Plan;
use pinch64_native::CompileError;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::Instant;

pub(super) struct Job {
    pub camera: bool,
    /// The code's position in the cache.
    pub position: usize,
    pub pc: u16,
    pub words: Box<[u32]>,
    pub promote: bool,
}

pub(super) struct Made {
    pub position: usize,
    pub promote: bool,
    pub result: Result<Plan, CompileError>,
    pub nanos: u64,
}

pub(super) struct Compiler {
    /// Until dropped.
    ends: Option<(Sender<Job>, Receiver<Made>)>,
    thread: Option<JoinHandle<()>>,
    /// The thread holds the other end for as long as it runs.
    #[cfg(test)]
    pub running: std::sync::Weak<()>,
    /// Jobs whose outcome has not come back.
    owed: usize,
}

impl Compiler {
    /// None if the host has no thread to give.
    pub fn start() -> Option<Self> {
        let (jobs, asked) = channel::<Job>();
        let (send, made) = channel();
        #[cfg(test)]
        let runs = std::sync::Arc::new(());
        #[cfg(test)]
        let running = std::sync::Arc::downgrade(&runs);
        let thread = std::thread::Builder::new()
            .name("rsp-compiler".into())
            .spawn(move || {
                #[cfg(test)]
                let _runs = runs;
                for job in asked {
                    let begin = Instant::now();
                    let result = Plan::lower(job.pc, &job.words, job.promote, job.camera);
                    let made = Made {
                        position: job.position,
                        promote: job.promote,
                        result,
                        nanos: begin.elapsed().as_nanos() as u64,
                    };
                    // Nobody waits for the rest once the cache is dropped.
                    if send.send(made).is_err() {
                        return;
                    }
                }
            })
            .ok()?;
        Some(Self {
            ends: Some((jobs, made)),
            thread: Some(thread),
            owed: 0,
            #[cfg(test)]
            running,
        })
    }

    #[inline]
    pub fn owes(&self) -> bool {
        self.owed != 0
    }

    /// Whether the thread takes the job.
    pub fn ask(&mut self, job: Job) -> bool {
        let (jobs, _) = self.ends.as_ref().expect("not dropped");
        let asked = jobs.send(job).is_ok();
        self.owed += usize::from(asked);
        asked
    }

    /// The next outcome, if there is one by now, or any that is owed if it
    /// can `wait`.
    pub fn made(&mut self, wait: bool) -> Option<Made> {
        let (_, made) = self.ends.as_ref().expect("not dropped");
        let made = if wait && self.owes() {
            made.recv().map_err(|_| TryRecvError::Disconnected)
        } else {
            made.try_recv()
        };
        match made {
            Ok(made) => {
                self.owed -= 1;
                Some(made)
            }
            Err(TryRecvError::Empty) => None,
            // It panicked. The interpreter keeps what it owes.
            Err(TryRecvError::Disconnected) => {
                self.owed = 0;
                None
            }
        }
    }
}

impl Drop for Compiler {
    /// Wait for the block in hand, so that no thread outlives the machine: a
    /// frontend can unload this code afterwards.
    fn drop(&mut self) {
        self.ends = None;
        if let Some(thread) = self.thread.take() {
            // A panic there has been reported and left the guest as it was.
            let _ = thread.join();
        }
    }
}
