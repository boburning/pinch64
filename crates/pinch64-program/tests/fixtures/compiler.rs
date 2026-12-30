// SPDX-License-Identifier: GPL-3.0-or-later

//! Failure and publication-race fixture. Always a child of a public test.

use std::{
    env, fs,
    io::Write,
    os::unix::process::CommandExt,
    process::{self, Command},
};

fn main() {
    let version = env::args_os().nth(1).is_some_and(|s| s == "--version");
    if let Some(compiler) = env::var_os("COMPILER") {
        if version {
            fs::write(env::var_os("DESTINATION").unwrap(), b"previous").unwrap();
        }
        panic!(
            "{}",
            Command::new(compiler).args(env::args_os().skip(1)).exec()
        );
    }
    if version {
        println!("mock");
        return;
    }
    let path = env::current_exe().unwrap().with_file_name("starts");
    let mut output = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    output.write_all(b"x\n").unwrap();
    process::exit(17);
}
