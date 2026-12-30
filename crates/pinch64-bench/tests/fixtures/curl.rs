// SPDX-License-Identifier: GPL-3.0-or-later

//! Offline stand-in. Reject credentials and request names in the argv or
//! environment. Read only the expected synthetic config from stdin.

use std::{
    env, fs,
    io::{Read, Write},
    process::exit,
};

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    assert_eq!(args[0], "--disable");
    assert!(args.iter().all(|arg| !arg.contains("sentinel")
        && !arg.contains("invalid")
        && !arg.contains("Test")
        && !arg.contains("PRIVATE")));
    for key in [
        "PINCH64_LIBRARY_HOST",
        "PINCH64_CF_CLIENT_ID",
        "PINCH64_CF_CLIENT_SECRET",
    ] {
        assert!(env::var_os(key).is_none());
    }
    let value = |key| args.windows(2).find(|pair| pair[0] == key).unwrap()[1].as_str();
    assert_eq!(value("--max-time"), "60");
    assert_eq!(value("--max-redirs"), "0");
    assert_eq!(value("--proto"), "=https");
    assert_eq!(value("--config"), "-");
    assert_eq!(value("--write-out"), "\n%{http_code}");
    assert!(!args.iter().any(|s| s == "-L" || s == "--location"));
    let mut request = String::new();
    std::io::stdin().read_to_string(&mut request).unwrap();
    let mut lines = request.lines();
    let path = match lines.next().unwrap() {
        "url = \"https://example.invalid/pinch64-testing/catalog.json\"" => "index",
        "url = \"https://example.invalid/roms/gb/Test%20%231%20%2B%202.gb\"" => "source",
        _ => exit(6),
    };
    let maximum = if path == "index" {
        4 * 1024 * 1024
    } else {
        128 * 1024 * 1024
    };
    assert_eq!(value("--max-filesize"), maximum.to_string());
    if env::var_os("NO_HEADERS").is_none() {
        assert_eq!(
            lines.next(),
            Some("header = \"CF-Access-Client-Id: sentinel-id\"")
        );
        assert_eq!(
            lines.next(),
            Some("header = \"CF-Access-Client-Secret: sentinel-secret\"")
        );
    }
    assert!(lines.next().is_none());
    let mut calls = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("calls")
        .unwrap();
    writeln!(calls, "{path}").unwrap();
    let mut out = std::io::stdout().lock();
    match env::var("RESPONSE").as_deref() {
        Ok("redirect") => out.write_all(b"sentinel-location\n302").unwrap(),
        Ok("partial") => out.write_all(b"sentinel-body\n206").unwrap(),
        Ok("empty") => out.write_all(b"\n200").unwrap(),
        Ok("error") => {
            eprintln!("sentinel-error");
            exit(7);
        }
        Ok("hold") => {
            fs::write("worker", std::process::id().to_string()).unwrap();
            std::thread::sleep(std::time::Duration::from_secs(70));
        }
        Ok("oversized") => {
            for _ in 0..=maximum / (64 * 1024) {
                if out.write_all(&[b'x'; 64 * 1024]).is_err() {
                    return;
                }
            }
        }
        _ => {
            out.write_all(&fs::read(path).unwrap()).unwrap();
            out.write_all(b"\n200").unwrap();
        }
    }
}
