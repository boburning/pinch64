// SPDX-License-Identifier: GPL-3.0-or-later

//! A single controller read selects one of two disjoint counting loops.
//! Either session can finish first. A last-writer-wins store loses one loop.

use super::*;

const STORE: &str = "plans";
const LOOPS: [&str; 2] = ["26100001", "26100002"];

fn setup() -> Work {
    let (mut code, _) = cartridge::console_read();
    code.extend([
        0x1620_0004,
        0, // BNE s1, zero, second
        0x2610_0001,
        0x1000_fffe,
        0, // first: s0 += 1 and repeat
        0x2610_0002,
        0x1000_fffe,
        0, // second: s0 += 2 and repeat
    ]);
    let w = Work::compatibility(&code);
    w.put("neutral", "0 0x0 0 0\n");
    w.put("pressed", "0 0x8000 0 0\n");
    w
}

fn entry(w: &Work) -> PathBuf {
    let dirs: Vec<_> = fs::read_dir(w.path(STORE))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(dirs.len(), 1);
    private(&dirs[0]);
    dirs[0].clone()
}

fn session(w: &Work, input: &str, root: &Path, fields: &str) -> Value {
    let args = [
        "run",
        "--fields",
        fields,
        "--share-by-request",
        "--input",
        input,
        CART,
    ];
    let interpreted = w.invoke(&args);
    assert!(interpreted.get("learned").is_none());
    let mut cmd = w.hybrid(&args);
    let learned = w.check(cmd.arg("--learn-store").arg(root), 0);
    assert_eq!(learned["report"], interpreted["report"]);
    assert!(learned["learned"]["stopped"].is_null());
    let store = &learned["learned"]["store"];
    let first = &learned["share_by_request"][0]["share"]["compiled"];
    eprintln!("{input} {fields} fields, report equal, {store}, first compiled {first}");
    learned
}

fn cold(result: &Value) {
    assert_eq!(result["learned"]["store"]["loaded"], 0);
    assert_eq!(result["share_by_request"][0]["share"]["compiled"], 0);
    assert_eq!(result["learned"]["store"]["saved"], 1);
}

fn warm(result: &Value, functions: u64) {
    assert_eq!(
        result["learned"]["store"],
        json!({"loaded":functions, "saved":functions})
    );
    assert!(n(&result["share_by_request"][0]["share"]["compiled"]) > 0);
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn sessions_reuse_and_extend_the_cartridges_plan() {
    let w = setup();
    let root = w.path(STORE);
    for flag in ["--learn", "--plan", "--record", "--fallback-record"] {
        w.refused(
            &[
                "run",
                "--fields",
                "1",
                "--learn-store",
                STORE,
                flag,
                PLAN,
                CART,
            ],
            2,
        );
    }
    assert!(!root.exists());
    cold(&session(&w, "neutral", &root, "25"));
    let dir = entry(&w);
    let path = dir.join("learned.plan");
    private(&path);
    private(&dir.join("sha256"));
    let first = fs::read_to_string(&path).unwrap();
    assert!(first.contains(LOOPS[0]) && !first.contains(LOOPS[1]));
    warm(&session(&w, "neutral", &root, "3"), 1);
    let more = session(&w, "pressed", &root, "25");
    assert_eq!(more["learned"]["store"], json!({"loaded":1, "saved":2}));
    let both = fs::read_to_string(&path).unwrap();
    assert!(both.ends_with(&first) && both.contains(LOOPS[1]));
    warm(&session(&w, "pressed", &root, "3"), 2);

    // A byte-swapped dump has the same normalized identity. A change to
    // unused data with both counting loops intact must still start cold.
    let mut cart = w.bytes(CART);
    for pair in cart.as_chunks_mut::<2>().0 {
        pair.swap(0, 1);
    }
    w.put(CART, &cart);
    warm(&session(&w, "neutral", &root, "3"), 2);
    *cart.last_mut().unwrap() ^= 1;
    w.put(CART, cart);
    cold(&session(&w, "neutral", &root, "25"));
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
    assert_eq!(fs::read_to_string(path).unwrap(), both);
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn damaged_or_stale_plans_start_cold() {
    let w = setup();
    let root = w.path(STORE);
    cold(&session(&w, "neutral", &root, "25"));
    let dir = entry(&w);
    let path = dir.join("learned.plan");
    let original = fs::read_to_string(&path).unwrap();
    let altered = original.replace(LOOPS[0], LOOPS[1]);
    assert_ne!(altered, original);
    for damaged in [&original[..original.len() / 2], &altered] {
        fs::write(&path, damaged).unwrap();
        cold(&session(&w, "neutral", &root, "25"));
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }

    // A different compiler reports a different version. Even moving the
    // old plan AND its checksum to that slot must not reach the compiler.
    w.mock_compiler();
    let args = ["run", "--fields", "3", CART];
    let interpreted = w.invoke(&args);
    let changed = || {
        let mut cmd = w.hybrid(&args);
        cmd.args(["--learn-store", STORE])
            .env("PATH", w.root())
            .env_remove("COMPILER");
        let result = w.check(&mut cmd, 0);
        assert_eq!(result["report"], interpreted["report"]);
        assert_eq!(result["learned"]["store"], json!({"loaded":0,"saved":0}));
        assert_eq!(result["share"]["compiled"], 0);
        assert!(!w.path("starts").exists());
    };
    changed();
    let other = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| *p != dir)
        .unwrap();
    for name in ["learned.plan", "sha256"] {
        fs::copy(dir.join(name), other.join(name)).unwrap();
    }
    changed();
    warm(&session(&w, "neutral", &root, "3"), 1);
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn concurrent_sessions_keep_both_lessons() {
    let a = setup();
    let b = setup();
    let root = a.path(STORE);
    let (first, second) = std::thread::scope(|scope| {
        let task = scope.spawn(|| session(&a, "neutral", &root, "45"));
        let other = session(&b, "pressed", &root, "45");
        (task.join().unwrap(), other)
    });
    let stores = [&first, &second].map(|s| &s["learned"]["store"]);
    assert!(stores.iter().all(|s| s["loaded"] == 0));
    let mut sizes = stores.map(|s| n(&s["saved"]));
    sizes.sort();
    assert_eq!(sizes, [1, 2]);
    warm(&session(&a, "neutral", &root, "3"), 2);
    warm(&session(&b, "pressed", &root, "3"), 2);
}
