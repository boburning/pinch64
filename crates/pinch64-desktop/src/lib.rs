// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared desktop host services for the SDL diagnostic and Qt player.

#![forbid(unsafe_code)]

pub mod gamepad;
pub mod input;
mod pacing;
mod sound;
mod storage;

pub use pacing::{Pacer, pace_for};
pub use sound::{HostAudio, QueuePlan, Sound};
pub use storage::write_state;
