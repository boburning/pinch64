// SPDX-License-Identifier: GPL-3.0-or-later

//! Work with the renderer on a thread of its own.
//!
//! Upstream prepares the drawing on its command thread, and a scanout returns
//! only after that thread has taken every earlier command. For a field with
//! much drawing this takes milliseconds, which the caller can use. The same
//! goes for the memory the caller exchanges with the renderer around it.

use crate::{
    CommandError, HIDDEN_DIVISOR, RdpError, RdramAccess, TMEM_BYTES, ViRegister, check, ffi,
    host_index, is_forwarded,
    pending::{Promise, Submitted},
};
use std::{
    cell::Cell,
    marker::PhantomData,
    ptr::NonNull,
    sync::mpsc,
    thread::{self, JoinHandle},
};

/// RDP commands and pass boundaries for [`Rdp::submit`](crate::Rdp::submit)
/// and [`Processor::submit`].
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

    /// A list that the native renderer refuses. For tests.
    #[doc(hidden)]
    pub fn refused() -> Self {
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

/// The renderer while nothing else uses it: for its caller
/// ([`Rdp::processor`](crate::Rdp::processor)) or for work on the renderer's
/// own thread ([`Rdp::send_field`](crate::Rdp::send_field)).
pub struct Processor<'a> {
    raw: NonNull<ffi::Rdp>,
    rdram: NonNull<u8>,
    rdram_bytes: usize,
    picture: Option<Promise>,
    exclusive: PhantomData<&'a mut ()>,
}

// SAFETY: the renderer has no tie to one thread, and a `Processor` is its only
// user.
unsafe impl Send for Processor<'_> {}

impl<'a> Processor<'a> {
    /// # Safety
    ///
    /// For `'a`, `raw` is live, without a host mapping, and nothing else uses
    /// it. Its RDRAM is the `rdram_bytes` from `rdram`. `picture` is promised
    /// by this renderer's `Outstanding`.
    pub(crate) unsafe fn new(
        raw: NonNull<ffi::Rdp>,
        rdram: NonNull<u8>,
        rdram_bytes: usize,
        picture: Option<Promise>,
    ) -> Self {
        Self {
            raw,
            rdram,
            rdram_bytes,
            picture,
            exclusive: PhantomData,
        }
    }

    /// See [`Rdp::rdram`](crate::Rdp::rdram).
    pub fn rdram(&mut self) -> Result<RdramAccess<'_>, RdpError> {
        // SAFETY: the guard borrows this renderer's only user.
        unsafe { self.access() }
    }

    /// [`Self::rdram`] for the whole time this user has.
    pub(crate) fn into_rdram(self) -> Result<RdramAccess<'a>, RdpError> {
        // SAFETY: the guard takes this user's place.
        unsafe { self.access() }
    }

    /// # Safety
    ///
    /// For `'b`, nothing but the guard uses the renderer.
    unsafe fn access<'b>(&self) -> Result<RdramAccess<'b>, RdpError> {
        // SAFETY: `raw` is live.
        check(unsafe { ffi::p64_rdp_begin_host_access(self.raw.as_ptr()) })?;
        // SAFETY: all renderer and coherency writes are retired, no command can
        // be submitted while the guard is the only user, and the allocation is
        // live.
        let words =
            unsafe { std::slice::from_raw_parts_mut(self.rdram.as_ptr(), self.rdram_bytes) };
        Ok(RdramAccess {
            words,
            raw: Some(self.raw),
        })
    }

    /// See [`Rdp::read_hidden_rdram`](crate::Rdp::read_hidden_rdram).
    pub fn read_hidden_rdram(&mut self, offset: usize, out: &mut [u8]) -> Result<(), RdpError> {
        self.check_hidden_range(offset, out.len())?;
        // SAFETY: `raw` is live and `out` is valid for `out.len()` writes; the
        // shim checks the range against its own size too.
        check(unsafe {
            ffi::p64_rdp_read_hidden_rdram(self.raw.as_ptr(), offset, out.as_mut_ptr(), out.len())
        })
    }

    /// See [`Rdp::write_hidden_rdram`](crate::Rdp::write_hidden_rdram).
    pub fn write_hidden_rdram(&mut self, offset: usize, values: &[u8]) -> Result<(), RdpError> {
        self.write_hidden_spans([(offset, values)])
    }

    /// As [`Self::write_hidden_rdram`] for several ranges that do not
    /// overlap, with one wait and one submission for all of them.
    pub fn write_hidden_spans<'v>(
        &mut self,
        spans: impl IntoIterator<Item = (usize, &'v [u8])>,
    ) -> Result<(), RdpError> {
        let spans = spans
            .into_iter()
            .map(|(offset, values)| {
                self.check_hidden_range(offset, values.len())?;
                Ok(ffi::HiddenSpan {
                    offset,
                    input: values.as_ptr(),
                    size: values.len(),
                })
            })
            .collect::<Result<Vec<_>, RdpError>>()?;
        // SAFETY: `raw` is live, and every span borrows its values for this
        // call.
        check(unsafe {
            ffi::p64_rdp_write_hidden_rdram(self.raw.as_ptr(), spans.as_ptr(), spans.len())
        })
    }

    fn check_hidden_range(&self, offset: usize, len: usize) -> Result<(), RdpError> {
        offset
            .checked_add(len)
            .filter(|&end| end <= self.rdram_bytes / HIDDEN_DIVISOR)
            .map(|_| ())
            .ok_or(RdpError::InvalidArgument)
    }

    /// See [`Rdp::tmem`](crate::Rdp::tmem).
    pub fn tmem(&mut self) -> Result<Vec<u8>, RdpError> {
        let mut words = vec![0; TMEM_BYTES];
        // SAFETY: `raw` is live and `words` has exactly the TMEM size.
        check(unsafe {
            ffi::p64_rdp_read_tmem(self.raw.as_ptr(), words.as_mut_ptr(), words.len())
        })?;
        // Upstream keeps TMEM, like RDRAM, as little-endian 32-bit words.
        Ok((0..TMEM_BYTES).map(|b| words[host_index(b)]).collect())
    }

    /// See [`Rdp::submit`](crate::Rdp::submit).
    pub fn submit(&mut self, commands: &CommandList) -> Result<(), RdpError> {
        // SAFETY: `raw` is live and not in use elsewhere.
        unsafe { commands.enqueue(self.raw.as_ptr()) }
    }

    /// Submit `registers`, then scan out into the picture that
    /// [`Rdp::send_field`](crate::Rdp::send_field) returned, without waiting
    /// for the GPU. Only once, and only in the work of a field.
    pub fn scan_out(&mut self, registers: &[(ViRegister, u32)]) -> Result<(), RdpError> {
        let picture = self.picture.take().ok_or(RdpError::InvalidArgument)?;
        let raw = self.raw.as_ptr();
        // SAFETY: `raw` is live and not in use elsewhere. Its `Outstanding`
        // holds the promised picture.
        let submitted = registers
            .iter()
            .try_for_each(|&(register, value)| unsafe { set_vi_register(raw, register, value) })
            .and_then(|()| unsafe { scanout_pending(raw) });
        let result = submitted.as_ref().map(|_| ()).map_err(|error| *error);
        picture.keep(submitted);
        result
    }
}

type Work = Box<dyn FnOnce() -> Result<(), RdpError> + Send>;

struct Worker {
    work: mpsc::Sender<Work>,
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
    /// Run `work` on the thread. Until [`Self::wait`] returns, the caller
    /// keeps everything that it uses live and unused.
    pub(crate) fn send(&mut self, work: Work) -> Result<(), RdpError> {
        let worker = match &mut self.worker {
            Some(worker) => worker,
            none => none.insert(Worker::start().map_err(|_| RdpError::Internal)?),
        };
        worker.work.send(work).map_err(|_| RdpError::Internal)?;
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

    /// Whether all work since the last rebuild succeeded.
    pub(crate) fn result(&self) -> Result<(), RdpError> {
        self.failure.get().map_or(Ok(()), Err)
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            drop(worker.work);
            // A panic there already failed its field. Debug builds also pass
            // it on, so that a failed check of theirs cannot go unnoticed.
            if let Err(panic) = worker.thread.join()
                && cfg!(debug_assertions)
                && !thread::panicking()
            {
                std::panic::resume_unwind(panic);
            }
        }
    }
}

impl Worker {
    fn start() -> std::io::Result<Self> {
        let (work, queue) = mpsc::channel::<Work>();
        let (done, results) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("pinch64-field".into())
            .spawn(move || {
                // SAFETY: this only names the thread to upstream.
                unsafe { ffi::p64_rdp_register_thread() };
                for work in queue {
                    if done.send(work()).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            work,
            results,
            thread,
        })
    }
}
