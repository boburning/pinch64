// SPDX-License-Identifier: GPL-3.0-or-later

//! Write the four-controller diagnostic cartridge to stdout.

#[path = "../tests/support/mod.rs"]
mod support;

use std::io::{self, Write as _};

fn main() -> io::Result<()> {
    io::stdout()
        .lock()
        .write_all(&support::probe::probe(false, false))
}
