// SPDX-License-Identifier: GPL-3.0-or-later

//! Stand-ins for both Windows interop and the existing timed workload.
//! No Windows clock or actual player timing is exercised by these tests.

use std::{
    env, fs,
    io::Write,
    process::exit,
    time::{SystemTime, UNIX_EPOCH},
};

fn main() {
    let exe = env::current_exe().unwrap();
    let root = exe.parent().unwrap();
    let args = env::args().skip(1).collect::<Vec<_>>();
    if exe.file_name().unwrap() != "powershell.exe" {
        assert_eq!(args, ["--flag", "private argument"]);
        println!("private workload output");
        eprintln!("private workload diagnostics");
        if env::var_os("FAIL_WORK").is_some() {
            exit(7);
        }
        return;
    }
    assert_eq!(
        &args[..4],
        ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]
    );
    assert!(args[4].contains("GetTimestamp()") && args[4].contains("IsHighResolution"));
    let path = root.join("calls");
    let mut log = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&path)
        .unwrap();
    writeln!(log, "QPC").unwrap();
    let count = fs::read_to_string(path).unwrap().lines().count();
    let mode = env::var("FAKE_QPC").unwrap();
    if mode == "bad" || mode == "second-bad" && count == 2 {
        eprintln!("private provider diagnostic");
        println!("malformed private output");
    } else {
        match mode.as_str() {
            "zero" => println!("0 1"),
            "huge" => println!("1000000000 9223372036854775808"),
            "error" => exit(17),
            "far" => println!("1000000000 {}", count as u64 * 1_000_000_000_000_000),
            "good" | "second-bad" => println!(
                "1000000000 {}",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ),
            _ => panic!("unexpected QPC mode"),
        }
    }
}
