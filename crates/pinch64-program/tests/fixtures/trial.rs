// SPDX-License-Identifier: GPL-3.0-or-later

//! Minimal substitute for a research command, with no knowledge of verdicts.

use std::{env, fs, io::Write, path::Path, process, thread, time::Duration};

fn main() {
    let root = env::current_exe().unwrap().parent().unwrap().to_owned();
    let args: Vec<_> = env::args().skip(1).collect();
    assert!(env::vars_os().all(|(k, _)| !k.as_encoded_bytes().starts_with(b"PINCH64")));
    let mode = if args[1] == "bus-replay" {
        "replay"
    } else if let Some(i) = args.iter().position(|s| s == "--record") {
        let out = Path::new(&args[i + 1]);
        fs::create_dir(out).unwrap();
        fs::write(out.join("bus.log"), "recording").unwrap();
        fs::write(
            out.join("identity.json"),
            fs::read(root.join("identity")).unwrap(),
        )
        .unwrap();
        "logged"
    } else if args.iter().any(|s| s == "--plan") {
        "built"
    } else {
        "control"
    };
    let mut calls = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("calls"))
        .unwrap();
    writeln!(calls, "{mode}\0{}", args.join("\0")).unwrap();
    let fault = fs::read_to_string(root.join("fault")).unwrap();
    if mode == "replay" {
        eprintln!("diagnostic only: native 777");
    }
    match (mode, fault.as_str()) {
        ("replay", "diverged") => process::exit(1),
        ("replay", "no counts") => return,
        ("control", "silent") => process::exit(3),
        ("control", "stuck") => thread::sleep(Duration::from_secs(30)),
        ("control", "nested") => {
            println!("{}", "[".repeat(10000));
            return;
        }
        _ => {}
    }
    println!("{}", fs::read_to_string(root.join(mode)).unwrap());
    if mode == "built" && fault == "failed live" {
        process::exit(1);
    }
}
