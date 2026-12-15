// SPDX-License-Identifier: GPL-3.0-or-later

//! Write the four-controller diagnostic cartridge to stdout.

#[path = "../tests/support/mod.rs"]
mod support;

use std::io::{self, Write as _};

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let image = match (args.next(), args.next(), args.next()) {
        (None, None, None) => support::probe::probe(false, false),
        (Some(flag), None, None) if flag == "--count-sram" => {
            // Run the desktop persistence test's counter once before
            // polling. Its DMA buffer lies between code and the RDP list.
            support::probe::probe_with_prefix(support::count_sram(0xc00), false, false, 0)
        }
        (Some(flag), Some(port), None) if flag == "--rumble-port" => {
            let port = match port.to_str() {
                Some("1") => 1,
                Some("2") => 2,
                Some("3") => 3,
                Some("4") => 4,
                _ => return Err(usage()),
            };
            support::probe::probe_on(false, true, port - 1)
        }
        _ => return Err(usage()),
    };
    io::stdout().lock().write_all(&image)
}

fn usage() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "usage: four-port-probe [--count-sram | --rumble-port 1|2|3|4]",
    )
}
