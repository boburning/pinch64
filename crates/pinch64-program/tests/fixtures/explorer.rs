// SPDX-License-Identifier: GPL-3.0-or-later

//! A public headless stand-in. Each successive 9 requests retire another
//! hundred instructions. Checkpoint envelopes are supplied by the test.
//! Compiled separately with rustc, with no dependencies on the explorer.

use std::{
    env,
    fmt::Write as _,
    fs::{self, OpenOptions},
    io::Write as _,
    path::Path,
    process::exit,
    thread,
    time::{Duration, Instant},
};

fn append(path: &Path, data: &[u8]) {
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .unwrap()
        .write_all(data)
        .unwrap();
}

fn word(i: u32) -> u32 {
    match i % 100 {
        98 => 0x03e00008,
        99 => 0,
        _ => 0x24020000 | i,
    }
}

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    assert_eq!(args[..4], ["cartridge", "run", "--format", "json"]);
    let has = |name: &str| args.iter().any(|v| v == name);
    let arg = |name: &str| args[args.iter().position(|v| v == name).unwrap() + 1].as_str();
    let exe = env::current_exe().unwrap();
    let root = exe.parent().unwrap();
    if root.join("check-environment").is_file() {
        // Both exploration and reconstruction must use the requested host settings.
        assert_eq!(env::var("PINCH64_NATIVE_RSP").as_deref(), Ok("0"));
        assert_eq!(env::var("PINCH64_RDP_DEFER").as_deref(), Ok("0"));
    }
    let fields: u32 = arg("--fields").parse().unwrap();
    let input = fs::read(arg("--input")).unwrap();
    if has("--expansion-pak") {
        exit(1);
    }
    if !has("--render") {
        exit(3);
    }
    let mut origin = 0;
    let mut checkpoint = None;
    if has("--state") {
        let data = fs::read_to_string(arg("--state")).unwrap();
        if data != "state" {
            let mut lines = data.lines();
            assert_eq!(lines.next(), Some("pinch64-cartridge-state 1"));
            let at: u32 = lines
                .nth(1)
                .unwrap()
                .strip_prefix("request ")
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(lines.next(), Some("render-scale 1"));
            let Some(text) = lines.next().unwrap().strip_prefix("authored checkpoint ") else {
                exit(24);
            };
            origin = text.parse().unwrap();
            checkpoint = Some(at);
            assert!(origin <= at && at < fields);
            for row in std::str::from_utf8(&input).unwrap().lines() {
                let n: u32 = row.split_whitespace().next().unwrap().parse().unwrap();
                assert!((origin..fields).contains(&n));
            }
        }
    }
    if has("--memory-out") {
        assert_eq!(arg("--memory"), "0:0x400000");
        if let Some(at) = checkpoint {
            assert_eq!(at, fields - 1);
        }
        let mut memory = vec![0; 0x40_0000];
        for i in 0..100 * ((fields - 1 - origin) / 9) {
            let at = 0x1000 + 4 * i as usize;
            memory[at..at + 4].copy_from_slice(&word(i).to_be_bytes());
        }
        if root.join("truncate").exists() {
            memory.pop();
        }
        fs::write(arg("--memory-out"), memory).unwrap();
        append(&root.join("dumps"), b"dump\n");
        return;
    }
    let start: u32 = arg("--retire-from").parse().unwrap();
    if let Some(at) = checkpoint {
        assert_eq!(at, start);
    }
    let calls = root.join("calls");
    append(
        &calls,
        format!("{start} {fields} {}\n", has("--state")).as_bytes(),
    );
    append(&root.join("trace"), &input);
    let ordinal = fs::read_to_string(calls).unwrap().lines().count();
    let config = fs::read_to_string(root.join("fault")).unwrap_or_default();
    let fault = config.strip_prefix(&format!("{ordinal}:")).unwrap_or("");
    let record = Path::new(arg("--retire-record"));
    let (request, path) = arg("--state-out").split_once('=').unwrap();
    let state = Path::new(path);
    let request: u32 = request.parse().unwrap();
    assert_eq!(request, fields - 1);
    if fault == "wait" {
        fs::write(record, "partial record").unwrap();
        fs::write(root.join("ready"), "").unwrap();
        let start = Instant::now();
        while !root.join("release").exists() {
            assert!(start.elapsed() < Duration::from_secs(120));
            thread::sleep(Duration::from_millis(10));
        }
    }
    let count = 100 * ((start - origin) / 9 + 1);
    let mut rows = String::new();
    for i in 0..count {
        if i > 0 {
            rows.push(',');
        }
        write!(rows, "[{},{},1]", 0x80001000 + 4 * i, word(i)).unwrap();
    }
    let requests = fields - start - u32::from(fault == "short");
    let sha = fs::read_to_string(root.join("cartridge")).unwrap();
    let json = format!(
        r#"{{"format":"pinch64-retire-record","version":2,"cartridge_sha256":"{sha}","from_request":{start},"requests":{requests},"retired":{count},"idle_skipped":0,"instructions":[{rows}],"call_targets":[],"idle":[]}}"#
    );
    fs::write(record, json).unwrap();
    if checkpoint.is_some() {
        let name = match fault {
            "wrong-request" => format!("checkpoint-{}", request - 1),
            "wrong-scale" => "other-scale".to_owned(),
            _ => format!("checkpoint-{request}"),
        };
        fs::copy(root.join(name), state).unwrap();
    } else {
        fs::write(state, "state").unwrap();
    }
    match fault {
        "empty" => fs::write(state, "").unwrap(),
        "receipt" | "extra" => {
            let name = if fault == "receipt" {
                "receipt.json"
            } else {
                "memory-400000.bin"
            };
            fs::write(state.with_file_name(name), "not expected").unwrap();
        }
        "script" => fs::write(arg("--input"), "changed").unwrap(),
        "record" => fs::write(record, r#"{"instructions":[]}"#).unwrap(),
        "error" => {
            eprintln!("PRIVATE path");
            exit(13);
        }
        _ => {}
    }
}
