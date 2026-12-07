// SPDX-License-Identifier: GPL-3.0-or-later

use std::env;
use std::ffi::OsStr;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    match (args.next().as_deref(), args.next()) {
        (None, None) => print_help(),
        (Some(flag), None) if flag == OsStr::new("--help") => print_help(),
        (Some(flag), None) if flag == OsStr::new("--version") => {
            println!("pinch64 {}", pinch64_core::VERSION);
        }
        _ => {
            eprintln!("Unrecognized arguments. Run pinch64 --help for usage.");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

fn print_help() {
    println!("Pinch64 headless foundation\n\nUsage: pinch64 [--help | --version]");
}
