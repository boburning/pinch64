// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_ci::{GitHub, required_state};

fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [cmd, sha] if cmd == "required-state" => {
            println!("{}", required_state(&mut GitHub::default(), sha)?);
        }
        [arg] if matches!(arg.as_str(), "-h" | "--help") => {
            println!("Usage: cargo xtask ci required-state <full main commit SHA>");
        }
        _ => {
            eprintln!("Usage: cargo xtask ci required-state <full main commit SHA>");
            std::process::exit(2);
        }
    }
    Ok(())
}
