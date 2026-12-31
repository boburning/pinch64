// SPDX-License-Identifier: GPL-3.0-or-later

//! The program under a name that no other package uses, so a training build
//! can select it alone in a package's feature graph (`crates/pinch64-package/src/training.rs`).
//! Its feature `trainer` also makes runs repeat the host's work exactly.

#![forbid(unsafe_code)]

fn main() -> std::process::ExitCode {
    pinch64_headless::main()
}
