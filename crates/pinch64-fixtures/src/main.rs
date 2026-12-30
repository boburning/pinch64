// SPDX-License-Identifier: GPL-3.0-or-later

use std::{env, path::Path};

fn main() -> std::io::Result<()> {
    let mut args = env::args_os().skip(1);
    match (args.next(), args.next()) {
        (Some(arg), None) if arg == "--help" || arg == "-h" => {
            println!("Usage: cargo xtask roms OUT_DIR");
            Ok(())
        }
        (Some(path), None) => pinch64_fixtures::write_roms(Path::new(&path)),
        _ => {
            eprintln!("Usage: cargo xtask roms OUT_DIR");
            std::process::exit(2)
        }
    }
}
