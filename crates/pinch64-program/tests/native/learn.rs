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
    assert!(runs.iter().all(|run| run.get("interval").is_none()));
    assert!(result.get("holdout").is_none());
    assert!(!w.path("work/holdout-control.0").exists());
    assert!(w.read("work/native.0").get("share_by_request").is_none());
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
fn coverage_after_the_countdown_in_each_learning_round() {
    let w = work();
    w.put("script", "0 0x0 0 0\n1 0x8000 5 -3\n");
    let (runner, interpreter) = (sibling("pinch64-hybrid"), sibling("pinch64"));
    let mut args = arguments(runner.to_str().unwrap(), interpreter.to_str().unwrap());
    args.extend(["--input", "script", "--share-from-request", "1"]);
    let program = Path::new(PROGRAM);
    let result = invoke(&w, program, &args);
    assert_eq!(result["passed"], true);
    let [initial, rebuilt] = array(&result["runs"]) else {
        panic!()
    };
    // The first stop is in the countdown. Run just that far with each
    // plan, without sampling. The difference must describe the calls.
    for (round, run) in [initial, rebuilt].into_iter().enumerate() {
        let prefix = w.invoke(&[
            "run",
            CART,
            "--fields",
            "1",
            "--discard-draws",
            "--input",
            "script",
            "--plan",
            &format!("work/plan.{round}"),
        ]);
        let complete = w.read(&format!("work/native.{round}"));
        let stops = &complete["report"]["fields"];
        assert_eq!(stops[0], prefix["report"]["fields"][0]);
        assert_eq!(run["share"], complete["share"]);
        let retired = n(&stops[1]["at"]["retired"]) - n(&stops[0]["at"]["retired"]);
        let mut share = json!({});
        for key in [
            "compiled",
            "interpreted",
            "stepped_inside",
            "stepped_outside",
            "by_word",
        ] {
            share[key] = json!(n(&run["share"][key]) - n(&prefix["share"][key]));
        }
        assert_eq!(
            run["interval"],
            json!({
                "first_request":1, "last_request":1, "retired":retired, "share":share,
                "compiled_percent":100.0 * n(&share["compiled"]) as f64 / retired as f64
            })
        );
    }
    let compiled = |run: &Value| n(&run["interval"]["share"]["compiled"]);
    assert!(compiled(rebuilt) >= compiled(initial) + 122_880);

    let resume = [&args[..], &["--resume"]].concat();
    fs::remove_file(w.path("work/native.1")).unwrap();
    assert_eq!(invoke(&w, program, &resume), result);
    let mut changed = args;
    *changed.last_mut().unwrap() = "0";
    changed.push("--resume");
    let (_, err) = w.output(&mut w.cmd(program, &changed), 2, 120);
    assert!(err.contains("other inputs or options"));

    // Shifting all row numbers keeps the arithmetic and still includes
    // request 1. The interpreted run establishes the correct numbering.
    let mut first = w.read("work/native.0");
    let mut shifted = first.clone();
    for row in shifted["share_by_request"].as_array_mut().unwrap() {
        row["request"] = json!(n(&row["request"]) + 1);
    }
    w.put("work/native.0", shifted.to_string());
    w.output(&mut w.cmd(program, &resume), 2, 120);

    // A different guest result before the interval still stops learning.
    first["report"]["fields"][0]["at"]["faults"] = json!(9);
    w.put("work/native.0", first.to_string());
    let (out, _) = w.output(&mut w.cmd(program, &resume), 1, 120);
    let failed: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(failed["passed"], false);
    assert_eq!(array(&failed["runs"]).len(), 1);
}

#[test]
#[ignore = "requires ordinary and Linux research binaries and clang"]
fn another_script_checks_only_the_final_plan() {
    use pinch64_fixtures::{bne, branch_back};
    let w = Work::new();
    // After the 12,288 calls, poll the controller and EEPROM. A press
    // skips the branch back to the poll and counts forever in s4.
    let (mut poll, top) = super::cartridge::console_read();
    poll.extend([bne(17, 0, 3), 0]);
    poll.extend(branch_back(&poll, top));
    poll.extend([0x2694_0001, 0x1000_fffe, 0]);
    let code = super::rebuild::route_then(true, &poll);
    let mut cart = production(&code, ENTRY).0;
    cart[0x3c..0x40].copy_from_slice(b"ED\0\x10");
    w.put(CART, cart);
    let mut save = [0; 512];
    save[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
    w.put("save", save);
    w.put("train", "0 0x0 0 0\n");
    w.put("other", "0 0x0 0 0\n1 0x8000 5 -3\n");
    let (runner, interpreter) = (sibling("pinch64-hybrid"), sibling("pinch64"));
    let args = [
        "learn",
        "--work",
        "work",
        "--fields",
        "3",
        "--seed-fields",
        "1",
        "--no-render",
        CART,
        "--binary",
        runner.to_str().unwrap(),
        "--interpreter",
        interpreter.to_str().unwrap(),
        "--input",
        "train",
        "--save",
        "save",
        "--expansion-pak",
        "--share-from-request",
        "1",
        "--holdout-input",
        "other",
    ];
    let program = Path::new(PROGRAM);
    let result = invoke(&w, program, &args);
    assert_eq!(result["passed"], true);
    assert_eq!(array(&result["runs"]).len(), 2);
    let holdout = &result["holdout"];
    assert_eq!(holdout["report_equal"], true);
    let buttons = |r: &Value| n(&r["report"]["cpu"]["gpr"][17]) as u32;
    let train = w.read("work/native.1");
    assert_eq!(buttons(&train), 0);
    assert_eq!(
        train["report"]["launch"]["input_sha256"],
        hash(&w.path("train"))
    );

    let separate = |plan: &str| {
        w.invoke(&[
            "run",
            CART,
            "--fields",
            "3",
            "--discard-draws",
            "--save",
            "save",
            "--expansion-pak",
            "--input",
            "other",
            "--plan",
            plan,
        ])
    };
    let final_plan = separate("work/plan.1");
    let seed_plan = separate("work/plan.0");
    assert_eq!(buttons(&final_plan), 0x8000_05fd);
    assert_ne!(final_plan["share"], train["share"]);
    let compiled = |run: &Value| n(&run["share"]["compiled"]);
    assert!(compiled(&final_plan) >= compiled(&seed_plan) + 122_880);
    assert_eq!(holdout["share"], final_plan["share"]);
    assert_eq!(result["runs"][1]["share"], train["share"]);
    let control = "work/holdout-control.0";
    let native = "work/holdout-native.1";
    for name in [control, native] {
        private(&w.path(name));
        let run = w.read(name);
        assert_eq!(run["report"], final_plan["report"]);
        assert!(run.get("fallback").is_none());
    }
    assert_eq!(compiled(&w.read(control)), 0);
    let required = &final_plan["report"]["fields"];
    let total = n(&required[2]["at"]["retired"]);
    assert_eq!(
        holdout["interval"]["retired"],
        total - n(&required[0]["at"]["retired"])
    );
    assert_eq!(
        holdout["compiled_percent"],
        json!(100.0 * compiled(&final_plan) as f64 / total as f64)
    );

    // Interrupt just the last step. A changed second input or a copied
    // pair of agreeing training reports must not count as a check.
    let resume = [&args[..], &["--resume"]].concat();
    fs::remove_file(w.path(native)).unwrap();
    w.put(&format!("{native}.part"), "{");
    assert_eq!(invoke(&w, program, &resume), result);
    let original = w.bytes("other");
    w.put("other", "0 0x4000 0 0\n");
    let (_, err) = w.output(&mut w.cmd(program, &resume), 2, 120);
    assert!(err.contains("other inputs or options"));
    w.put("other", original);
    let correct = w.bytes(control);
    w.put(control, w.bytes("work/interpreted.0"));
    w.put(native, train.to_string());
    let (_, err) = w.output(&mut w.cmd(program, &resume), 2, 120);
    assert!(err.contains("unexpected holdout control"));
    w.put(control, correct);

    // Training still matches, but the other script was not reproduced.
    let (out, _) = w.output(&mut w.cmd(program, &resume), 1, 120);
    let failed: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(failed["passed"], false);
    assert_eq!(failed["runs"], result["runs"]);
    assert_eq!(failed["holdout"]["report_equal"], false);

    // Never start the extra session if training itself disagrees.
    for file in [control, native] {
        fs::remove_file(w.path(file)).unwrap();
    }
    let mut last = train;
    last["report"]["fields"][0]["at"]["faults"] = json!(9);
    w.put("work/native.1", last.to_string());
    let (out, _) = w.output(&mut w.cmd(program, &resume), 1, 120);
    let failed: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(failed["runs"][1]["report_equal"], false);
    assert!(failed.get("holdout").is_none());
    assert!(!w.path(control).exists() && !w.path(native).exists());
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
