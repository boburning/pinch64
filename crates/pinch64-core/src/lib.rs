// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared guest machine library. Host configuration and I/O belong to adapters.

#![forbid(unsafe_code)]

/// Build version of the shared core.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

mod execution;
mod machine;

pub use execution::{Access, ExecutionExit, RunReport, RunRequest};
pub use machine::{CpuObservation, DelaySlot, GuestTime, Machine, PhysicalAddress, VirtualAddress};
