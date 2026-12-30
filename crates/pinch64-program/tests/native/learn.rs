// SPDX-License-Identifier: GPL-3.0-or-later

//! One command must give what the separate steps give, go on after an
//! interruption and fail when a native report differs.

use super::rebuild::{invoke, route};
use super::*;
use std::time::Instant;

const LEARN: [&str; 9] = [
    "learn",
    "--work",
    "work",
    "--fields",
    "2",
    "--seed-fields",
    "1",
    "--no-render",
    CART,
];

fn work() -> Work {
    let w = Work::new();
    w.put(CART, production(&route(true), ENTRY).0);
    w
}

fn arguments<'a>(runner: &'a str, interpreter: &'a str) -> Vec<&'a str> {
    let mut args = LEARN.to_vec();
    args.extend(["--binary", runner, "--interpreter", interpreter]);
    args
}

#[test]
#[ignore = "requires ordinary and Linux research binaries and clang"]
fn one_command_equals_the_separate_steps() {
    let w = work();
    let (runner, interpreter) = (sibling("pinch64-hybrid"), sibling("pinch64"));
    let mut cart = w.bytes(CART);
    cart[0x3c..0x40].copy_from_slice(b"ED\0\x10"); // with an EEPROM
    w.put(CART, cart);
    w.put("save", [7; 512]);
    w.put("script", "0 0x0 0 0\n1 0x8000 5 -3\n");
    let mut args = arguments(runner.to_str().unwrap(), interpreter.to_str().unwrap());
    args.extend(["--input", "script", "--save", "save", "--expansion-pak"]);
    let tool = |args: &[&str]| invoke(&w, Path::new(PROGRAM), args);
    let result = tool(&args);
    assert_eq!(result["passed"], true);
    let runs = array(&result["runs"]);
    assert_eq!(runs.len(), 2);
    assert!(runs.iter().all(|run| run["report_equal"] == true));
    // The unpacked function has ten words and runs 12,288 times.
    assert!(n(&runs[1]["share"]["compiled"]) >= n(&runs[0]["share"]["compiled"]) + 122_880);
    assert_eq!(result["map_sha256"], hash(&w.path("work/map.1")));

    // Every run has every setting.
    let (script, save) = (hash(&w.path("script")), hash(&w.path("save")));
    for run in ["interpreted.0", "native.0", "native.1"] {
        assert_eq!(
            w.read(&format!("work/{run}"))["report"]["launch"],
            json!({"save_sha256":save,"input_sha256":script,"expansion_pak":true})
        );
    }
    let seed = w.read("work/seed.0");
    assert_eq!(seed["expansion_pak"], true);
    assert_eq!(seed["input"]["script_sha256"], json!(script));
    assert_eq!(seed["save"]["initial_sha256"], json!(save));

    let build = ["map-build", "--no-sweep", CART, "work/record.0", "--out"];
    tool(&[&build[..], &["first"]].concat());
    tool(
        &[
            &build[..],
            &["second", "--fallback-record", "work/words.0"],
            &["work/native.0", "--fallback-memory", "work/memory.0"],
        ]
        .concat(),
    );
    tool(&["derived-image", "--out", "whole", CART, "work/memory.0"]);
    tool(&["native-plan", "second", "whole", "plan"]);
    for (ours, theirs) in [
        ("map.0", "first"),
        ("map.1", "second"),
        ("image.1", "whole"),
        ("plan.1", "plan"),
    ] {
        let ours = format!("work/{ours}");
        private(&w.path(&ours));
        assert!(w.bytes(&ours) == w.bytes(theirs), "{ours}");
    }

    // A run without its final report runs again. Earlier ones are kept.
    fs::remove_file(w.path("work/native.1")).unwrap();
    w.put("work/native.1.part", "{");
    let kept = fs::metadata(w.path("work/native.0"))
        .unwrap()
        .modified()
        .unwrap();
    let resumed = [&args[..], &["--resume"]].concat();
    assert_eq!(tool(&resumed), result);
    let now = fs::metadata(w.path("work/native.0")).unwrap();
    assert_eq!(now.modified().unwrap(), kept);
    for changed in [&args[..], &[&resumed[..], &["--rounds", "2"]].concat()] {
        let mut cmd = w.cmd(Path::new(PROGRAM), changed);
        w.output(&mut cmd, 2, 120);
    }
}

#[test]
#[ignore = "requires ordinary and Linux research binaries and clang"]
fn a_different_report_fails() {
    let w = work();
    let interpreter = sibling("pinch64");
    // Change the faults of the native reports only.
    w.put(
        "runner",
        format!(
            "#!/bin/sh\ncase \"$*\" in *--plan*) \"{0}\" \"$@\" | sed 's/\"faults\": *[0-9]*/\"faults\":9/';; \
             *) exec \"{0}\" \"$@\";; esac\n",
            sibling("pinch64-hybrid").display()
        ),
    );
    fs::set_permissions(w.path("runner"), fs::Permissions::from_mode(0o700)).unwrap();
    let args = arguments("runner", interpreter.to_str().unwrap());
    let mut cmd = w.cmd(Path::new(PROGRAM), &args);
    let result: Value = serde_json::from_slice(&w.output(&mut cmd, 1, 120).0).unwrap();
    assert_eq!(result["passed"], false);
    assert_eq!(array(&result["runs"]).len(), 1);
}

#[test]
#[ignore = "requires ordinary and Linux research binaries and clang"]
fn a_run_that_outlives_the_command_keeps_the_directory() {
    let w = work();
    let interpreter = sibling("pinch64");
    // Hold the first native run until the test lets it go, or two minutes.
    w.put(
        "runner",
        format!(
            "#!/bin/sh\ncase \"$*\" in *--fallback-map*) touch held; i=0; \
             while [ ! -e go ] && [ $i -lt 2400 ]; do sleep 0.05; i=$((i+1)); done;; esac\n\
             exec \"{}\" \"$@\"\n",
            sibling("pinch64-hybrid").display()
        ),
    );
    fs::set_permissions(w.path("runner"), fs::Permissions::from_mode(0o700)).unwrap();
    let args = arguments("runner", interpreter.to_str().unwrap());
    let mut command = w.cmd(Path::new(PROGRAM), &args).spawn().unwrap();
    let start = Instant::now();
    let wait = || {
        assert!(start.elapsed() < Duration::from_secs(120));
        std::thread::sleep(Duration::from_millis(50));
    };
    while !w.path("held").exists() {
        wait();
    }
    command.kill().unwrap();
    command.wait().unwrap();
    let resumed = [&args[..], &["--resume"]].concat();
    let (_, errors) = w.output(&mut w.cmd(Path::new(PROGRAM), &resumed), 2, 120);
    assert!(errors.contains("another run is using the work directory"));
    w.put("go", "");
    let lock = fs::File::open(w.path("work/.run.lock")).unwrap();
    while lock.try_lock().is_err() {
        wait();
    }
    drop(lock);
    let result = invoke(&w, Path::new(PROGRAM), &resumed);
    assert_eq!(result["passed"], true);
}

#[test]
#[ignore = "requires ordinary and Linux research binaries and clang"]
fn a_run_of_a_replaced_file_is_not_kept() {
    let w = work();
    let interpreter = sibling("pinch64");
    let runner = |extra: &str| {
        format!(
            "#!/bin/sh\ncase \"$*\" in *--fallback-map*) {extra};; esac\nexec \"{}\" \"$@\"\n",
            sibling("pinch64-hybrid").display()
        )
    };
    // The first native run puts another file in its own place.
    w.put("other", runner(":"));
    let original = runner("[ -e done ] || { touch done; mv other runner; }");
    w.put("runner", &original);
    for name in ["runner", "other"] {
        fs::set_permissions(w.path(name), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let args = arguments("runner", interpreter.to_str().unwrap());
    let (_, errors) = w.output(&mut w.cmd(Path::new(PROGRAM), &args), 2, 120);
    assert!(errors.contains("an input or a binary changed during the native run"));
    assert!(w.path("work/interpreted.0").exists());
    assert!(!w.path("work/native.0").exists());
    w.put("runner", &original);
    let resumed = [&args[..], &["--resume"]].concat();
    assert_eq!(invoke(&w, Path::new(PROGRAM), &resumed)["passed"], true);
}
