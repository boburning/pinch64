// SPDX-License-Identifier: GPL-3.0-or-later

//! Check the actual fallback writer and compare to independent accounting.

use super::*;
use rustix::fs::{CWD, Mode, mkfifoat};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    os::unix::fs::symlink,
};

const LIMIT: usize = 262_144;
const OUT: &str = "fallback words";
const OBSERVE: [&str; 6] = [
    "--plan",
    PLAN,
    "--fallback-record",
    OUT,
    "--fallback-map",
    MAP,
];
type Pairs = BTreeMap<(u32, u32), [u64; 3]>;

fn fixture() -> Work {
    let w = Work::production(false);
    w.tool(&["native-plan", MAP, CART, PLAN]);
    w
}

fn setup(w: &Work, code: &[u32], size: u32) {
    w.put(CART, image(code));
    w.put(MAP,format!("[[section]]\nname='.text'\nrom=4096\nvram=0x80000400\nsize={size}\nfunctions=[{{name='setup',vram=0x80000400,size={size}}}]\n"));
    w.tool(&["native-plan", MAP, CART, PLAN]);
}

fn command(w: &Work, fields: &str, args: &[&str]) -> Command {
    // Only this child must start with a permissive umask. POSIX sh sets it
    // without changing the mask of any concurrently running Cargo test.
    let mut command = w.cmd(
        Path::new("/bin/sh"),
        &["-c", r#"umask 000; exec "$@""#, "sh"],
    );
    command
        .arg(sibling("pinch64-hybrid"))
        .args(["cartridge", "run", CART, "--fields", fields])
        .args(args);
    command
}

fn invoke(w: &Work, cmd: &mut Command, status: i32) -> Value {
    let (output, err) = w.output(cmd, status, 90);
    if status != 0 {
        assert!(output.is_empty());
        assert!(!err.contains(w.root().to_str().unwrap()));
        return Value::String(err);
    }
    serde_json::from_slice(&output).unwrap()
}

fn observe(w: &Work, fields: &str, args: &[&str], status: i32) -> Value {
    let mut cmd = command(w, fields, &OBSERVE);
    invoke(w, cmd.args(args), status)
}

fn record(w: &Work, run: &Value, limit: usize, derived: Option<&str>) -> (Value, Pairs) {
    assert_eq!(
        fs::metadata(w.path(OUT)).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let raw = w.bytes(OUT);
    assert!(raw.len() < 32 * 1024 * 1024);
    assert!(
        !std::str::from_utf8(&raw)
            .unwrap()
            .contains(w.root().to_str().unwrap())
    );
    let data: Value = serde_json::from_slice(&raw).unwrap();
    let keys: BTreeSet<_> = data
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        BTreeSet::from([
            "format",
            "version",
            "inputs",
            "interval",
            "timing",
            "drawing_percent",
            "share",
            "limit",
            "observations_complete",
            "words",
            "call_targets",
            "unknown",
            "dropped",
            "unrepresentable",
            "idle_ticks",
            "idle_budget"
        ])
    );
    assert_eq!(data["format"], "pinch64-native-fallback");
    assert_eq!(data["version"], 1);
    let report = &run["report"];
    let fields = array(&report["fields"]);
    assert_eq!(
        data["interval"],
        json!({
        "requests":fields.len(),"events":fields.iter().filter(|s|!s["event_tick"].is_null()).count(),
        "takeover_ticks":report["takeover_ticks"],"last":fields.last(),"state_digest":report["state_digest"]})
    );
    assert_eq!(data["share"], run["share"]);
    assert_eq!(data["timing"], report["timing"]);
    assert_eq!(data["drawing_percent"], 100);
    let inputs = &data["inputs"];
    hex(&inputs["runtime_sha256"]);
    assert_eq!(
        *inputs,
        json!({"runtime_sha256":inputs["runtime_sha256"],"rom_sha256":report["rom_sha256"],
        "map_sha256":hash(&w.path(MAP)),"plan_sha256":hash(&w.path(PLAN)),
        "derived_image_sha256":derived.map(|name|hash(&w.path(name)))})
    );
    assert_eq!(data["limit"], limit);
    assert_eq!(data["call_targets"], json!([]));
    let mut pairs = Pairs::new();
    for row in array(&data["words"]) {
        let [pc, word, a, b, c] = array(row) else {
            panic!()
        };
        let key = (
            u32::try_from(n(pc)).unwrap(),
            u32::try_from(n(word)).unwrap(),
        );
        assert_eq!(key.0 % 4, 0);
        assert!(pairs.last_key_value().is_none_or(|(prev, _)| *prev < key));
        let counts = [n(a), n(b), n(c)];
        assert_ne!(counts, [0; 3]);
        assert!(pairs.insert(key, counts).is_none());
    }
    assert!(pairs.len() <= limit);
    for name in ["unknown", "unrepresentable"] {
        assert_eq!(data[name], json!([0, 0, 0]));
    }
    assert_eq!(array(&data["dropped"]).len(), 3);
    for (i, path) in ["interpreted", "stepped_inside", "stepped_outside"]
        .iter()
        .enumerate()
    {
        assert_eq!(
            pairs.values().map(|r| r[i]).sum::<u64>() + n(&data["dropped"][i]),
            n(&run["share"][path])
        );
    }
    assert_eq!(
        data["observations_complete"],
        data["dropped"] == json!([0, 0, 0])
    );
    assert_eq!(
        run["fallback"],
        json!({"sha256":digest(&raw),"inputs":inputs,
        "pairs":pairs.len(),"observations_complete":data["observations_complete"]})
    );
    (data, pairs)
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn actual_words_preserve_dispatch_state_and_bus_bytes() {
    let w = fixture();
    let plain = invoke(
        &w,
        &mut command(&w, "2", &["--plan", PLAN, "--record", RECORD]),
        0,
    );
    assert!(plain.get("fallback").is_none() && !w.path(OUT).exists());
    assert!(plain.get("share_by_request").is_none());
    let observed = observe(&w, "2", &["--record", "other", "--share-by-request"], 0);
    assert_eq!(plain["report"], observed["report"]);
    assert_eq!(plain["share"], observed["share"]);
    assert!(n(&observed["share"]["compiled"]) > 0);
    check_requests(&w, &observed);
    // The plan covers setup. By the second request only the uncompiled
    // arithmetic loop remains, with no more exceptions.
    let tail = &observed["share_by_request"][1]["share"];
    assert_eq!(tail["compiled"], 0);
    assert_eq!(tail["stepped_inside"], 0);
    assert_eq!(tail["stepped_outside"], 0);
    assert!(n(&tail["interpreted"]) > 0);
    assert_eq!(w.bytes(IDENTITY), w.bytes("other/identity.json"));
    let bus = w.bytes(BUS);
    assert_eq!(bus, w.bytes("other/bus.log"));
    let (data, pairs) = record(&w, &observed, LIMIT, None);
    let tag = b"pinch64/hybrid-bus/v2\0";
    assert!(bus.starts_with(tag));
    let runtime: String = bus[tag.len()..tag.len() + 32]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(data["inputs"]["runtime_sha256"], runtime);
    assert_eq!(data["observations_complete"], true);
    assert_eq!(data["interval"]["events"], 2);
    assert_eq!(data["interval"]["last"]["at"]["faults"], 4);
    for pair in [
        (0x8000_0180, 0x401a_7000),
        (0x8000_0188, 0x409a_7000),
        (0x8000_0190, 0x4200_0018),
    ] {
        assert_eq!(pairs[&pair], [0, 0, 4]);
    }
    assert_eq!(pairs[&(0x8000_018c, 0x26b5_0001)], [4, 0, 0]);
    assert_eq!(pairs[&(ENTRY, 0x4080_6000)], [0, 1, 0]);
    assert!(!pairs.contains_key(&(ENTRY + 4, 0x3c08_a000)));
    assert!(
        !pairs
            .keys()
            .any(|&(pc, word)| (ENTRY..ENTRY + 256).contains(&pc) && word == 0x0c)
    );
    let increment = ENTRY + 4 * (guest().len() as u32 - 16 - 3);
    let laps = n(&observed["report"]["cpu"]["gpr"][11]);
    assert!(laps > 1000);
    assert_eq!(pairs[&(increment, 0x256b_0001)], [laps, 0, 0]);
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn cap_and_normalized_cartridge_with_a_separate_map_image() {
    let w = fixture();
    let mut cart = w.bytes(CART);
    w.put("derived", [cart.as_slice(), b"derived image only"].concat());
    let original = digest(&cart);
    for pair in cart.as_chunks_mut::<2>().0 {
        pair.swap(0, 1);
    }
    w.put(CART, cart);
    assert_ne!(original, hash(&w.path(CART)));
    let observed = observe(
        &w,
        "1",
        &["--derived-image", "derived", "--fallback-limit", "1"],
        0,
    );
    let (data, pairs) = record(&w, &observed, 1, Some("derived"));
    assert_eq!(data["inputs"]["rom_sha256"], original);
    assert_eq!(
        pairs.keys().copied().collect::<Vec<_>>(),
        [(0x803f_f880, 0x27bd_ffa0)]
    );
    assert_eq!(data["observations_complete"], false);
    assert!(array(&data["dropped"]).iter().all(|v| n(v) > 0));
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn store_replacement_and_idle_budget_are_distinct() {
    // SW at 80000410 installs ADDIU s0,zero,42 over itself.
    let w = Work::new();
    let mut code = vec![
        0x3c08_a000,
        0x3c09_2410,
        0x3529_002a,
        0x2411_0000,
        0xad09_0410,
        0x1220_fffe,
        0x2631_0001,
        0x1000_ffff,
        0,
    ];
    code.extend([0; 16]);
    setup(&w, &code, 16);
    let observed = observe(&w, "1", &["--fallback-limit", "262144"], 0);
    let (data, pairs) = record(&w, &observed, LIMIT, None);
    assert_eq!(
        array(&observed["report"]["cpu"]["gpr"])[16..18],
        [json!(42), json!(2)]
    );
    for word in [0xad09_0410, 0x2410_002a] {
        assert_eq!(pairs[&(0x8000_0410, word)], [1, 0, 0]);
    }
    assert_eq!(data["interval"]["events"], 0);
    assert!(data["interval"]["last"]["event_tick"].is_null());
    assert!(n(&data["idle_ticks"]) >= n(&data["idle_budget"]));
    assert!(n(&data["idle_budget"]) > 0);
    assert!(!pairs.contains_key(&(0x8000_041c, 0x1000_ffff)));
}

#[test]
#[ignore = "requires Linux research binary"]
fn refuse_incomplete_requests_and_inputs_without_naming_them() {
    let w = fixture();
    for args in [
        ["--fallback-record", OUT, "--fallback-map", MAP],
        ["--plan", PLAN, "--fallback-record", OUT],
        ["--plan", PLAN, "--fallback-map", MAP],
        ["--plan", PLAN, "--derived-image", CART],
        ["--plan", PLAN, "--fallback-limit", "1"],
        ["--plan", PLAN, "--fallback-memory", "memory"],
    ] {
        invoke(&w, &mut command(&w, "1", &args), 2);
    }
    observe(&w, "1", &["--fallback-limit", "0"], 2);
    observe(&w, "1", &["--fallback-limit", "262145"], 1);
    mkfifoat(CWD, w.path("pipe"), Mode::RUSR).unwrap();
    fs::File::create(w.path("huge"))
        .unwrap()
        .set_len(64 * 1024 * 1024 + 1)
        .unwrap();
    for path in ["absent", "pipe", "huge"] {
        observe(&w, "1", &["--derived-image", path], 1);
    }
    let good = w.bytes(MAP);
    for bad in [b"".as_slice(), b" \n", b"\xff"] {
        w.put(MAP, bad);
        observe(&w, "1", &[], 1);
    }
    w.put(MAP, good);
    w.put(PLAN, b"private-invalid-input");
    assert!(
        !observe(&w, "1", &[], 1)
            .as_str()
            .unwrap()
            .contains("private-invalid-input")
    );
    assert!(!w.path(OUT).exists());
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn stop_and_output_collisions_leave_no_new_record() {
    let w = fixture();
    observe(&w, "1", &["--record", OUT], 1);
    assert!(!w.path(OUT).exists());
    let mut cmd = command(
        &w,
        "1",
        &[
            "--plan",
            PLAN,
            "--fallback-record",
            "both/bus.log",
            "--fallback-map",
            MAP,
            "--record",
            "both",
        ],
    );
    invoke(&w, &mut cmd, 1);
    assert!(!w.path("both").exists());
    for taken in [OUT, "both", CART] {
        let both = ["--record", "both", "--fallback-memory", taken];
        observe(&w, "1", &both, 1);
        assert!(!w.path("both").exists() && !w.path(OUT).exists());
    }
    w.put(OUT, b"previous");
    observe(&w, "1", &[], 1);
    assert_eq!(w.bytes(OUT), b"previous");
    fs::remove_file(w.path(OUT)).unwrap();
    let original = w.bytes(PLAN);
    for target in [PLAN, "missing"] {
        symlink(w.path(target), w.path(OUT)).unwrap();
        observe(&w, "1", &[], 1);
        assert!(w.path(OUT).is_symlink());
        assert_eq!(w.bytes(PLAN), original);
        assert!(!w.path("missing").exists());
        fs::remove_file(w.path(OUT)).unwrap();
    }
    // A reserved CACHE after startup, while native code is active.
    fs::remove_file(w.path(PLAN)).unwrap();
    setup(&w, &[&[0x2411_0007, 0xbd12_0000][..], &[0; 15]].concat(), 8);
    let error = observe(&w, "1", &["--record", "failed"], 1);
    let error = error.as_str().unwrap();
    assert!(error.starts_with("cartridge stopped"), "{error}");
    assert!(!error.to_lowercase().contains("bd120000"));
    assert!(w.path("failed/bus.log").is_file());
    assert!(!w.path("failed/identity.json").exists() && !w.path(OUT).exists());
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn refuse_a_new_destination_arriving_during_compilation() {
    let w = fixture();
    w.mock_compiler();
    let path = env::var_os("PATH").unwrap();
    let compiler = env::split_paths(&path)
        .map(|p| p.join("clang"))
        .find(|p| p.is_file())
        .unwrap();
    let path = env::join_paths(std::iter::once(w.root().to_owned()).chain(env::split_paths(&path)))
        .unwrap();
    let mut cmd = command(&w, "1", &OBSERVE);
    cmd.env("PATH", path)
        .env("DESTINATION", w.path(OUT))
        .env("COMPILER", compiler);
    let error = invoke(&w, &mut cmd, 1);
    assert!(
        error.as_str().unwrap().contains("cannot publish"),
        "{error}"
    );
    assert_eq!(w.bytes(OUT), b"previous");
    assert!(fs::read_dir(w.root()).unwrap().all(|entry| {
        entry
            .unwrap()
            .path()
            .extension()
            .is_none_or(|e| e != "partial")
    }));
}
