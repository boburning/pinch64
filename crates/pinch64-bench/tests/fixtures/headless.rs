// SPDX-License-Identifier: GPL-3.0-or-later

//! Stand-in process for private replay and benchmark command tests. Reports
//! and save contents are authored by the caller, independently of this stub.

use std::{env, fs, io::Write, path::Path, process::exit, thread, time::Duration};

fn main() {
    let exe = env::current_exe().unwrap();
    let folder = exe.parent().unwrap();
    let args: Vec<_> = env::args().skip(1).collect();
    assert_eq!(&args[..2], &["cartridge", "run"]);
    let mut calls = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join("calls"))
        .unwrap();
    writeln!(calls, "{args:?}").unwrap();
    match env::var("TEST_ACTION").as_deref() {
        Ok("hang") => thread::sleep(Duration::from_secs(60)),
        Ok("fail") => {
            eprintln!("authored failure");
            exit(7);
        }
        Ok("change") => fs::write(args.last().unwrap(), b"changed").unwrap(),
        _ => {}
    }
    let option = |key| {
        args.windows(2)
            .find(|pair| pair[0] == key)
            .map(|pair| Path::new(&pair[1]))
    };
    let source = if let Some(output) = option("--save-out") {
        assert_eq!(
            env::current_dir().unwrap().canonicalize().unwrap(),
            output.parent().unwrap().canonicalize().unwrap()
        );
        let name = if let Some(first) = option("--save") {
            assert_eq!(
                fs::read(first).unwrap(),
                fs::read(folder.join("earn.sav")).unwrap()
            );
            if env::var_os("TEST_REPLACE").is_some() {
                fs::write(first, [0u8; 512]).unwrap();
            }
            "resume"
        } else {
            "earn"
        };
        fs::copy(folder.join(format!("{name}.sav")), output).unwrap();
        folder.join(format!("{name}.json"))
    } else if let Some(card) = option("--controller-pak") {
        assert_eq!(fs::metadata(card).unwrap().len(), 32768);
        assert_eq!(option("--vi-memory").unwrap(), Path::new("4"));
        assert!(args.iter().any(|arg| arg == "--rdp-draws"));
        assert!(
            fs::read_to_string(option("--input").unwrap())
                .unwrap()
                .contains("20 0x1000 0 0")
        );
        folder.join("varied.json")
    } else {
        exe.with_extension("json")
    };
    std::io::stdout()
        .write_all(&fs::read(source).unwrap())
        .unwrap();
}
