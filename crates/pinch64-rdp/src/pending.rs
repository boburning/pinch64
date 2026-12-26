// SPDX-License-Identifier: GPL-3.0-or-later

//! Scanouts whose pixels are read back after the renderer has moved on.

use crate::{RdpError, Scanout, check, ffi};
use std::{
    fmt, mem,
    ptr::NonNull,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

/// A visible VI scanout that the GPU may still be finishing.
///
/// Any thread can [`finish`](Self::finish) it while the renderer continues.
/// Dropping it unfinished discards the picture without waiting. It can outlive
/// its renderer, which reads the pixels of every one in use before it goes.
#[derive(Clone)]
pub struct PendingScanout {
    width: u32,
    height: u32,
    slot: Arc<Mutex<Slot>>,
}

enum Slot {
    Submitted(Submitted),
    // Kept for a repeat of the same picture.
    Read(Vec<[u8; 4]>),
    Failed(RdpError),
}

struct Submitted(NonNull<ffi::PendingScanout>);

// SAFETY: the shim lets any thread read or free a pending scanout while
// another uses the renderer. The slot's mutex admits one call at a time.
unsafe impl Send for Submitted {}

impl Drop for Submitted {
    fn drop(&mut self) {
        // SAFETY: the pointer came from the shim and is freed once. The
        // renderer is live: `Outstanding` shares every slot until it has
        // settled them, so none frees its scanout later than that.
        unsafe { ffi::p64_rdp_free_pending_scanout(self.0.as_ptr()) }
    }
}

impl PendingScanout {
    /// The error of a read that has already failed.
    pub(crate) fn failure(&self) -> Option<RdpError> {
        // A slot in use is still being read, so nothing has failed yet.
        match *self.slot.try_lock().ok()? {
            Slot::Failed(error) => Some(error),
            _ => None,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Wait for the GPU if needed and return the picture.
    pub fn finish(self) -> Result<Scanout, RdpError> {
        let (width, height) = (self.width, self.height);
        lock(&self.slot).read(width, height);
        let rgba = match Arc::try_unwrap(self.slot) {
            // Nothing can repeat the picture any more.
            Ok(slot) => slot
                .into_inner()
                .unwrap_or_else(PoisonError::into_inner)
                .into_pixels()?,
            Err(slot) => lock(&slot).pixels()?.clone(),
        };
        Ok(Scanout {
            width,
            height,
            rgba,
        })
    }
}

impl From<Scanout> for PendingScanout {
    /// A picture that is already in host memory.
    fn from(scanout: Scanout) -> Self {
        Self {
            width: scanout.width,
            height: scanout.height,
            slot: Arc::new(Mutex::new(Slot::Read(scanout.rgba))),
        }
    }
}

impl fmt::Debug for PendingScanout {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PendingScanout")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl Slot {
    fn pixels(&self) -> Result<&Vec<[u8; 4]>, RdpError> {
        match self {
            Self::Read(rgba) => Ok(rgba),
            Self::Failed(error) => Err(*error),
            Self::Submitted(_) => unreachable!("the slot was read"),
        }
    }

    fn into_pixels(self) -> Result<Vec<[u8; 4]>, RdpError> {
        self.pixels()?;
        let Self::Read(rgba) = self else {
            unreachable!("the slot has pixels")
        };
        Ok(rgba)
    }

    fn read(&mut self, width: u32, height: u32) {
        let Self::Submitted(submitted) = self else {
            return;
        };
        let mut rgba = vec![[0; 4]; width as usize * height as usize];
        let bytes = rgba.as_flattened_mut();
        // SAFETY: the scanout is live, the slot is locked and `bytes` is
        // writable for its whole length.
        let result = check(unsafe {
            ffi::p64_rdp_read_pending_scanout(submitted.0.as_ptr(), bytes.as_mut_ptr(), bytes.len())
        });
        *self = match result {
            Ok(()) => Self::Read(rgba),
            Err(error) => Self::Failed(error),
        };
    }
}

fn lock(slot: &Mutex<Slot>) -> MutexGuard<'_, Slot> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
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
    /// # Safety
    ///
    /// `raw` is a new pending scanout of this size, whose renderer calls
    /// [`Self::settle`] before it is destroyed.
    pub(crate) unsafe fn submit(
        &mut self,
        raw: NonNull<ffi::PendingScanout>,
        width: u32,
        height: u32,
    ) -> PendingScanout {
        let pending = PendingScanout {
            width,
            height,
            slot: Arc::new(Mutex::new(Slot::Submitted(Submitted(raw)))),
        };
        self.forget_latest();
        self.latest = Some(pending.clone());
        pending
    }

    pub(crate) fn latest(&self) -> Option<PendingScanout> {
        self.latest.clone()
    }

    /// Later fields cannot repeat the latest one.
    pub(crate) fn forget_latest(&mut self) {
        self.earlier.extend(self.latest.take());
        // Nobody else can take a new share of one that only this holds.
        self.earlier
            .retain(|pending| Arc::strong_count(&pending.slot) > 1);
    }

    /// Read back every scanout in use and free the rest, so that none refers
    /// to the renderer.
    pub(crate) fn settle(&mut self) {
        self.forget_latest();
        for pending in mem::take(&mut self.earlier) {
            lock(&pending.slot).read(pending.width, pending.height);
        }
    }
}
