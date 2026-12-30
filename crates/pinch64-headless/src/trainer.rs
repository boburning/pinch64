// SPDX-License-Identifier: GPL-3.0-or-later

//! The same program under a name that no other package uses, so a training build
//! can select it alone in a package's feature graph (`tools/package/training.py`).

#![forbid(unsafe_code)]

fn main() -> std::process::ExitCode {
    pinch64_headless::main()
}
