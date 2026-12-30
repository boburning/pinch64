// SPDX-License-Identifier: GPL-3.0-or-later

//! The research build needs crate-private access to the guest machine.
//! The ordinary core and host compile independently of this crate.

#![forbid(unsafe_code)]

include!(concat!(env!("OUT_DIR"), "/core/lib.rs"));

mod bus;
mod checkpoint;
mod fallback;
mod kernel;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod word_tests;
pub use bus::{BusEvent, BusIdentity, BusTiming, ReplayCounts, ReplayDivergence, ReplayFailure};
pub use checkpoint::{RegisterDifference, ReplayCheckpoint, ReplayMismatch};
pub use fallback::{FallbackCounts, FallbackRecord, FallbackSampler, MAX_FALLBACK_PAIRS};
pub use kernel::{Kernel, Turn};
pub use reference::fast::cartridge::{
    CartridgeCpu, CpuShare, IncompleteCapture, InterpreterStats, PendingDraw, Position,
};
