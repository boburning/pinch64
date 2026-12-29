// SPDX-License-Identifier: GPL-3.0-or-later

//! Scanouts whose pixels are read back after the renderer has moved on.

use crate::{RdpError, Scanout, check, ffi};
use std::{
    fmt, mem,
    ptr::NonNull,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
};

/// A VI scanout that the renderer or the GPU may still be working on.
///
/// Any thread can [`finish`](Self::finish) it while the renderer continues.
/// Dropping it unfinished discards the picture without waiting. It can outlive
/// its renderer, which reads the pixels of every one in use before it goes.
#[derive(Clone)]
pub struct PendingScanout(Arc<Shared>);

struct Shared {
    slot: Mutex<Slot>,
    // Signaled when the slot stops being `Promised`.
    kept: Condvar,
}

enum Slot {
    // The renderer's thread has yet to submit it.
    Promised,
    Submitted(Submitted),
    // Kept for a repeat of the same picture.
    Read(Scanout),
    Failed(RdpError),
}

/// A native scanout and its size.
pub(crate) struct Submitted {
    raw: NonNull<ffi::PendingScanout>,
    width: u32,
    height: u32,
}

impl Submitted {
    /// # Safety
    ///
    /// `raw` is a new pending scanout of this size, and its renderer's
    /// [`Outstanding`] gets it.
    pub(crate) unsafe fn new(raw: NonNull<ffi::PendingScanout>, width: u32, height: u32) -> Self {
        Self { raw, width, height }
    }

    fn read(&self) -> Result<Scanout, RdpError> {
        let (width, height) = (self.width, self.height);
        let mut rgba = vec![[0; 4]; width as usize * height as usize];
        let bytes = rgba.as_flattened_mut();
        // SAFETY: the scanout is live, its slot is locked and `bytes` is
        // writable for its whole length.
        check(unsafe {
            ffi::p64_rdp_read_pending_scanout(self.raw.as_ptr(), bytes.as_mut_ptr(), bytes.len())
        })?;
        Ok(Scanout {
            width,
            height,
            rgba,
        })
    }
}

// SAFETY: the shim lets any thread read or free a pending scanout while
// another uses the renderer. The slot's mutex admits one call at a time.
unsafe impl Send for Submitted {}

impl Drop for Submitted {
    fn drop(&mut self) {
        // SAFETY: the pointer came from the shim and is freed once. The
        // renderer is live: `Outstanding` shares every slot until it has
        // settled them, so none frees its scanout later than that.
        unsafe { ffi::p64_rdp_free_pending_scanout(self.raw.as_ptr()) }
    }
}

impl Shared {
    fn new(slot: Slot) -> Arc<Self> {
        Arc::new(Self {
            slot: Mutex::new(slot),
            kept: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait for the renderer and the GPU, and keep the picture in the slot.
    fn read(&self) -> MutexGuard<'_, Slot> {
        let mut slot = self
            .kept
            .wait_while(self.lock(), |slot| matches!(slot, Slot::Promised))
            .unwrap_or_else(PoisonError::into_inner);
        if let Slot::Submitted(submitted) = &*slot {
            *slot = match submitted.read() {
                Ok(scanout) => Slot::Read(scanout),
                Err(error) => Slot::Failed(error),
            };
        }
        slot
    }
}

impl PendingScanout {
    /// The error of a read that has already failed.
    pub(crate) fn failure(&self) -> Option<RdpError> {
        // A slot in use is still being read, so nothing has failed yet.
        match *self.0.slot.try_lock().ok()? {
            Slot::Failed(error) => Some(error),
            _ => None,
        }
    }

    /// Wait for the picture if needed and return it. It is empty when VI
    /// shows nothing.
    pub fn finish(self) -> Result<Scanout, RdpError> {
        drop(self.0.read());
        match Arc::try_unwrap(self.0) {
            // Nothing can repeat the picture any more.
            Ok(shared) => match shared
                .slot
                .into_inner()
                .unwrap_or_else(PoisonError::into_inner)
            {
                Slot::Read(scanout) => Ok(scanout),
                Slot::Failed(error) => Err(error),
                _ => unreachable!("the slot was read"),
            },
            Err(shared) => match &*shared.lock() {
                Slot::Read(scanout) => Ok(scanout.clone()),
                Slot::Failed(error) => Err(*error),
                _ => unreachable!("the slot was read"),
            },
        }
    }
}

impl From<Scanout> for PendingScanout {
    /// A picture that is already in host memory.
    fn from(scanout: Scanout) -> Self {
        Self(Shared::new(Slot::Read(scanout)))
    }
}

impl fmt::Debug for PendingScanout {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PendingScanout")
            .finish_non_exhaustive()
    }
}

/// The renderer's side of a picture that is not submitted yet.
pub(crate) struct Promise(Arc<Shared>);

impl Promise {
    pub(crate) fn keep(self, result: Result<Option<Submitted>, RdpError>) {
        *self.0.lock() = match result {
            Ok(Some(submitted)) => Slot::Submitted(submitted),
            Ok(None) => Slot::Read(Scanout {
                width: 0,
                height: 0,
                rgba: Vec::new(),
            }),
            Err(error) => Slot::Failed(error),
        };
    }
}

impl Drop for Promise {
    /// Release whoever waits, also after a panic that left it unkept.
    fn drop(&mut self) {
        let mut slot = self.0.lock();
        if matches!(*slot, Slot::Promised) {
            *slot = Slot::Failed(RdpError::Internal);
        }
        self.0.kept.notify_all();
    }
}

/// The scanouts a renderer has handed out and must settle before it goes.
///
/// It shares each of them rather than watching for the last user to leave: a
/// weak reference would already be dead while that user's thread was still
/// freeing the scanout.
#[derive(Default)]
pub(crate) struct Outstanding {
    /// The latest one, for a field that repeats its picture.
    latest: Option<PendingScanout>,
    earlier: Vec<PendingScanout>,
}

impl Outstanding {
    pub(crate) fn submit(&mut self, submitted: Submitted) -> PendingScanout {
        let pending = PendingScanout(Shared::new(Slot::Submitted(submitted)));
        self.forget_latest();
        self.latest = Some(pending.clone());
        pending
    }

    /// A picture that the renderer's thread is about to submit. No later field
    /// can repeat it.
    pub(crate) fn promise(&mut self) -> (PendingScanout, Promise) {
        self.forget_latest();
        let pending = PendingScanout(Shared::new(Slot::Promised));
        self.earlier.push(pending.clone());
        let promise = Promise(Arc::clone(&pending.0));
        (pending, promise)
    }

    pub(crate) fn latest(&self) -> Option<PendingScanout> {
        self.latest.clone()
    }

    /// Later fields cannot repeat the latest one.
    pub(crate) fn forget_latest(&mut self) {
        self.earlier.extend(self.latest.take());
        // Nobody else can take a new share of one that only this holds.
        self.earlier
            .retain(|pending| Arc::strong_count(&pending.0) > 1);
    }

    /// Read back every scanout in use and free the rest, so that none refers
    /// to the renderer.
    pub(crate) fn settle(&mut self) {
        self.forget_latest();
        for pending in mem::take(&mut self.earlier) {
            drop(pending.0.read());
        }
    }
}
