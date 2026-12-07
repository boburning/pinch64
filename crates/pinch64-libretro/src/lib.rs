// SPDX-License-Identifier: GPL-3.0-or-later

//! Thin libretro adapter for the M1 direct-load diagnostic.
//!
//! The guest machine, its time and its state live in `pinch64-core`. This crate
//! translates between that core and the libretro callbacks: one guest field per
//! `retro_run`, RetroPad input held for the field, RGBA5551 frames converted to
//! XRGB8888, guest PCM passed through unresampled, and core snapshots framed into
//! the fixed size libretro requires. The frontend owns pacing, presentation, audio
//! buffering and state files.

mod frontend;
pub mod session;
#[allow(
    dead_code,
    non_camel_case_types,
    non_upper_case_globals,
    clippy::all,
    reason = "generated from the pinned libretro.h; see README.md"
)]
mod sys;
