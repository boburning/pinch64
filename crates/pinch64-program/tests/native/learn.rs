// SPDX-License-Identifier: GPL-3.0-or-later

//! One command must give what the separate steps give, go on after an
//! interruption and fail when a native report differs.

use super::rebuild::{invoke, route};
use super::*;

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
    let args = arguments(runner.to_str().unwrap(), interpreter.to_str().unwrap());
    let tool = |args: &[&str]| invoke(&w, Path::new(PROGRAM), args);
    let result = tool(&args);
    assert_eq!(result["passed"], true);
    let runs = array(&result["runs"]);
    assert_eq!(runs.len(), 2);
    assert!(runs.iter().all(|run| run["report_equal"] == true));
    // The unpacked function has ten words and runs 12,288 times.
    assert!(n(&runs[1]["share"]["compiled"]) >= n(&runs[0]["share"]["compiled"]) + 122_880);
    assert_eq!(result["map_sha256"], hash(&w.path("work/map.1")));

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
    for changed in [&args[..], &[&resumed[..], &["--expansion-pak"]].concat()] {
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
