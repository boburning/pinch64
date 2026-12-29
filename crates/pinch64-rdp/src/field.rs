// SPDX-License-Identifier: GPL-3.0-or-later

//! Whole fields sent to the renderer from a thread of its own.
//!
//! Upstream prepares the drawing on its command thread, and a scanout returns
//! only after that thread has taken every earlier command. For a field with
//! much drawing this takes milliseconds, which the caller can use.

use crate::{
    CommandError, RdpError, ViRegister, check, ffi, is_forwarded,
    pending::{Promise, Submitted},
};
use std::{
    cell::Cell,
    ptr::NonNull,
    sync::mpsc,
    thread::{self, JoinHandle},
};

/// RDP commands and pass boundaries for [`Rdp::submit`](crate::Rdp::submit)
/// and [`Rdp::send_field`](crate::Rdp::send_field).
#[derive(Default)]
pub struct CommandList(Vec<Step>);

enum Step {
    /// Commands that each follow their length, at most a native batch.
    Commands(Vec<u32>),
    Seal,
}

impl CommandList {
    /// Appends one command, under the rules of
    /// [`Rdp::command`](crate::Rdp::command).
    pub fn command(&mut self, words: &[u32]) -> Result<(), CommandError> {
        if !is_forwarded(words)? {
            return Ok(());
        }
        let batch = match self.0.last_mut() {
            Some(Step::Commands(batch)) if batch.len() + 1 + words.len() <= ffi::BATCH_WORDS => {
                batch
            }
            _ => {
                self.0
                    .push(Step::Commands(Vec::with_capacity(ffi::BATCH_WORDS)));
                let Some(Step::Commands(batch)) = self.0.last_mut() else {
                    unreachable!("just appended")
                };
                batch
            }
        };
        batch.push(u32::try_from(words.len()).expect("at most 44 words"));
        batch.extend_from_slice(words);
        Ok(())
    }

    /// Ends the current pass here, as
    /// [`Rdp::seal_render_pass`](crate::Rdp::seal_render_pass) does.
    pub fn seal_render_pass(&mut self) {
        self.0.push(Step::Seal);
    }

    /// A list that the native renderer refuses.
    #[cfg(test)]
    pub(crate) fn refused() -> Self {
        Self(vec![Step::Commands(vec![1])])
    }

    /// # Safety
    ///
    /// `raw` is live, without a host mapping, and nothing else uses it.
    pub(crate) unsafe fn enqueue(&self, raw: *mut ffi::Rdp) -> Result<(), RdpError> {
        for step in &self.0 {
            // SAFETY: the caller's promise.
            unsafe {
                match step {
                    Step::Commands(batch) => enqueue_batch(raw, batch)?,
                    Step::Seal => queue_pass_boundary(raw, false)?,
                }
            }
        }
        Ok(())
    }
}

/// # Safety
///
/// As for [`CommandList::enqueue`].
pub(crate) unsafe fn enqueue_batch(raw: *mut ffi::Rdp, batch: &[u32]) -> Result<(), RdpError> {
    if batch.is_empty() {
        return Ok(());
    }
    let count = u32::try_from(batch.len()).expect("a bounded batch");
    // SAFETY: `batch` is valid for `count` reads during the call.
    check(unsafe { ffi::p64_rdp_enqueue_batch(raw, batch.as_ptr(), count) })
}

/// # Safety
///
/// As for [`CommandList::enqueue`].
pub(crate) unsafe fn queue_pass_boundary(raw: *mut ffi::Rdp, submit: bool) -> Result<(), RdpError> {
    // SAFETY: the caller's promise.
    check(unsafe { ffi::p64_rdp_flush_commands(raw, u8::from(submit)) })
}

/// # Safety
///
/// As for [`CommandList::enqueue`].
pub(crate) unsafe fn set_vi_register(
    raw: *mut ffi::Rdp,
    register: ViRegister,
    value: u32,
) -> Result<(), RdpError> {
    // SAFETY: the index is below upstream's register count.
    check(unsafe { ffi::p64_rdp_set_vi_register(raw, register as u32 / 4, value) })
}

/// # Safety
///
/// As for [`CommandList::enqueue`]. The renderer's `Outstanding` must get the
/// result.
pub(crate) unsafe fn scanout_pending(raw: *mut ffi::Rdp) -> Result<Option<Submitted>, RdpError> {
    let mut scanout = std::ptr::null_mut();
    let (mut width, mut height) = (0, 0);
    // SAFETY: the output pointers are live throughout the call.
    check(unsafe { ffi::p64_rdp_scanout_pending(raw, &mut scanout, &mut width, &mut height) })?;
    // SAFETY: the shim returned this new scanout with its size.
    Ok(NonNull::new(scanout).map(|scanout| unsafe { Submitted::new(scanout, width, height) }))
}

struct Field {
    raw: *mut ffi::Rdp,
    commands: CommandList,
    registers: Vec<(ViRegister, u32)>,
    picture: Promise,
}

// SAFETY: the renderer has no tie to one thread, and `Sender::send`'s caller
// keeps every other thread from using it until this field is done.
unsafe impl Send for Field {}

impl Field {
    fn run(self) -> Result<(), RdpError> {
        let raw = self.raw;
        // SAFETY: `Sender::send`'s caller guarantees that `raw` is live and
        // used only here until the result is received. Its `Outstanding` holds
        // the promised picture.
        let submitted = unsafe {
            self.commands
                .enqueue(raw)
                .and_then(|()| {
                    self.registers
                        .iter()
                        .try_for_each(|&(register, value)| set_vi_register(raw, register, value))
                })
                .and_then(|()| scanout_pending(raw))
        };
        let result = submitted.as_ref().map(|_| ()).map_err(|error| *error);
        self.picture.keep(submitted);
        result
    }
}

struct Worker {
    fields: mpsc::Sender<Field>,
    results: mpsc::Receiver<Result<(), RdpError>>,
    thread: JoinHandle<()>,
}

/// The renderer's own thread, started by its first field.
#[derive(Default)]
pub(crate) struct Sender {
    worker: Option<Worker>,
    busy: Cell<bool>,
    failure: Cell<Option<RdpError>>,
}

impl Sender {
    /// # Safety
    ///
    /// `raw` is live and without a host mapping. Until [`Self::wait`] returns
    /// nothing else uses or frees it.
    pub(crate) unsafe fn send(
        &mut self,
        raw: *mut ffi::Rdp,
        commands: CommandList,
        registers: Vec<(ViRegister, u32)>,
        picture: Promise,
    ) -> Result<(), RdpError> {
        let worker = match &mut self.worker {
            Some(worker) => worker,
            none => none.insert(Worker::start().map_err(|_| RdpError::Internal)?),
        };
        worker
            .fields
            .send(Field {
                raw,
                commands,
                registers,
                picture,
            })
            .map_err(|_| RdpError::Internal)?;
        self.busy.set(true);
        Ok(())
    }

    /// Wait until the thread no longer uses the renderer.
    pub(crate) fn wait(&self) {
        if !self.busy.replace(false) {
            return;
        }
        let worker = self.worker.as_ref().expect("a busy sender has a thread");
        // The thread ends without a result only after a panic.
        let result = worker.results.recv().unwrap_or(Err(RdpError::Internal));
        if let Err(error) = result {
            self.failure.set(Some(error));
        }
    }

    /// Whether every field since the last rebuild was sent.
    pub(crate) fn result(&self) -> Result<(), RdpError> {
        self.failure.get().map_or(Ok(()), Err)
    }

    pub(crate) fn forget_failure(&mut self) {
        self.failure.set(None);
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            drop(worker.fields);
            // A panic there already failed its field.
            let _ = worker.thread.join();
        }
    }
}

impl Worker {
    fn start() -> std::io::Result<Self> {
        let (fields, queue) = mpsc::channel::<Field>();
        let (done, results) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("pinch64-field".into())
            .spawn(move || {
                // SAFETY: this only names the thread to upstream.
                unsafe { ffi::p64_rdp_register_thread() };
                for field in queue {
                    if done.send(field.run()).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            fields,
            results,
            thread,
        })
    }
}
