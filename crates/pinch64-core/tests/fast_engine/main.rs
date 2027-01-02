// SPDX-License-Identifier: GPL-3.0-or-later

//! The fast engine inside a whole machine, against small guests that check
//! themselves.

#[cfg(feature = "graphics-tasks")]
mod graphics_tasks;
mod guests;
mod host;
mod switch;
