// SPDX-License-Identifier: GPL-3.0-or-later

//! The research build needs crate-private access to the guest machine.
//! The ordinary core and host compile independently of this crate.

#![forbid(unsafe_code)]

include!(concat!(env!("OUT_DIR"), "/core/lib.rs"));

mod kernel;
pub use kernel::{Kernel, Turn};
