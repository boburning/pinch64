// SPDX-License-Identifier: GPL-3.0-or-later

//! Thin libretro adapter for cartridge images and the M1 direct-load
//! diagnostic.
//!
//! The guest machine, its time and its state live in `pinch64-core`. This crate
//! translates between that core and the libretro callbacks: one guest field per
//! `retro_run`, RetroPad input held for the field, RGBA5551 frames converted to
//! XRGB8888, guest PCM passed through unresampled, and core snapshots framed into
//! the fixed size libretro requires. Cartridges boot through `pinch64-host`'s
//! cartridge session, with their committed save exposed as libretro save
//! memory. The frontend owns pacing, presentation, audio buffering, save files
//! and state files.

mod frontend;
pub mod retro;
mod save;
#[allow(
    dead_code,
    non_camel_case_types,
    non_upper_case_globals,
    clippy::all,
    reason = "generated from the pinned libretro.h; see README.md"
)]
mod sys;
#[cfg(feature = "rdp")]
#[allow(
    dead_code,
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    clippy::all,
    reason = "generated from the pinned libretro_vulkan.h; see README.md"
)]
mod sys_vulkan;
#[cfg(feature = "rdp")]
mod vulkan;
