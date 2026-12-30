// SPDX-License-Identifier: GPL-3.0-or-later

use std::{env, path::Path};

const USAGE: &str = "Usage: cargo xtask roms [--seven-zip] OUT_DIR

Write public benchmark images. With --seven-zip, use 7z to generate the
host's independent archive fixtures in a new or empty directory instead.";

fn main() -> std::io::Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [arg] if arg == "--help" || arg == "-h" => {
            println!("{USAGE}");
            Ok(())
        }
        [key, dir] if key == "--seven-zip" => pinch64_fixtures::seven_zip::generate(Path::new(dir)),
        [dir] if !dir.as_encoded_bytes().starts_with(b"-") => {
            pinch64_fixtures::write_roms(Path::new(dir))
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2)
        }
    }
}
