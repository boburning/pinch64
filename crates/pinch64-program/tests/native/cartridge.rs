// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use pinch64_fixtures::{andi, bne, branch_back, lui, lw, ori, program_vi, sw};
use std::os::unix::fs::symlink;

#[test]
#[ignore = "requires Linux research binary and clang"]
fn kernel_fields_recording_and_replay() {
    let w = Work::compatibility(&guest());
    let control = w.invoke(&["run", "--fields", "2", CART, "--record", RECORD]);
    let built = w.invoke(&[
        "run",
        "--fields",
        "2",
        CART,
        "--record",
        "second run",
        "--plan",
        PLAN,
        "--share-by-request",
    ]);
    let report = &control["report"];
    assert_eq!(built["report"], *report);
    let retired = check_guest(report, &w.path(CART));
    assert_eq!(control["share"]["compiled"], 0);
    assert!(n(&built["share"]["compiled"]) > retired / 2);
    check_requests(&w, &built);
    assert!(n(&built["share_by_request"][1]["share"]["by_word"]) > 0);
    for run in [&control, &built] {
        assert!(n(&run["thread_cpu_ns"]) > 0);
        check_share(run, retired);
    }
    for name in ["bus.log", "identity.json"] {
        let path = w.path(RECORD).join(name);
        assert_eq!(
            fs::read(&path).unwrap(),
            fs::read(w.path("second run").join(name)).unwrap()
        );
        private(&path);
    }
    private(&w.path(RECORD));
    let receipt = w.read(IDENTITY);
    check_receipt(&receipt, report);
    let plain = w.invoke(&REPLAY);
    let replay = ["bus-replay", "--identity", IDENTITY, BUS, "--plan", PLAN];
    let generated = w.invoke(&replay);
    // Same entry, stale first instruction. Even interior entries must fall back.
    w.put(PLAN, w.text(PLAN).replacen("40806000", "40806001", 1));
    assert_eq!(w.invoke(&replay), plain);
    assert_eq!(plain["compiled"], 0);
    assert!(n(&generated["compiled"]) > n(&generated["interpreted"]));
    for result in [&plain, &generated] {
        check_replay(result, &receipt, retired);
    }
}

fn recording() -> Work {
    let w = Work::compatibility(&guest());
    w.invoke(&["run", "--fields", "1", CART, "--record", RECORD]);
    w
}

#[test]
#[ignore = "requires Linux research binary"]
fn refuse_a_receipt_with_other_recording_timing_before_compiling() {
    let w = recording();
    let receipt = w.read(IDENTITY);
    w.put(PLAN, "not a plan");
    let refuse = |data: String| {
        w.put(IDENTITY, data);
        let error = w.refused(
            &["bus-replay", "--identity", IDENTITY, "--plan", PLAN, BUS],
            1,
        );
        assert!(error.contains("recording timing"), "{error}");
        assert!(!error.contains(w.root().to_str().unwrap()));
    };
    // Keep the recorder's field order, not the JSON map's sorted keys.
    // Serde can read these positional forms. Only the named-object guard
    // should reject a sequence of otherwise valid fields.
    assert_eq!(receipt["contract"], contract());
    let fast = &receipt["contract"]["timing"];
    let version = n(&fast["version"]);
    let at = &receipt["at"];
    refuse(
        json!([
            receipt["contract"],
            at,
            receipt["starts"],
            receipt["checkpoints"],
            receipt["sha256"]
        ])
        .to_string(),
    );
    // Perturb the checked receipt across every prior version and the
    // next one. A profile bump must never turn a negative case positive.
    let other_versions = (1..version)
        .chain([version + 1])
        .map(|v| ("/contract/timing/version", json!(v)));
    for (key, value) in [
        ("/contract", json!([fast, 100])),
        ("/contract/timing", json!(["fast", version, fast["costs"]])),
        ("/at", json!([at["retired"], at["faults"]])),
        ("/contract/drawing_percent", json!(50)),
        (
            "/contract/timing",
            json!({"name":"exact","version":1,"costs":{}}),
        ),
        ("/contract/timing/name", json!("unknown")),
        ("/contract/timing/version", json!(true)),
        ("/contract/timing/costs/line_fill_ticks", json!(0)),
    ]
    .into_iter()
    .chain(other_versions)
    {
        let mut wrong = receipt.clone();
        *wrong.pointer_mut(key).unwrap() = value;
        refuse(wrong.to_string());
    }
    for (key, field, remove) in [
        ("/at", "other", false),
        ("", "contract", true),
        ("/contract/timing/costs", "slice_ticks", true),
        ("/contract/timing/costs", "another_override", false),
    ] {
        let mut wrong = receipt.clone();
        let object = wrong.pointer_mut(key).unwrap().as_object_mut().unwrap();
        if remove {
            assert!(object.remove(field).is_some());
        } else {
            object.insert(field.into(), json!(1));
        }
        refuse(wrong.to_string());
    }
    refuse(format!("{receipt}{}", " ".repeat(4096)));
    for key in ["line_fill_ticks", "version", "drawing_percent"] {
        let marker = format!("\"{key}\":");
        let text = receipt.to_string();
        assert_eq!(text.matches(&marker).count(), 1);
        refuse(text.replace(&marker, &format!("{marker}0,{marker}")));
    }
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn wrong_receipt_and_truncated_log() {
    let w = recording();
    let original = w.bytes(IDENTITY);
    let mut receipt = w.read(IDENTITY);
    receipt["sha256"][0] = json!(n(&receipt["sha256"][0]) ^ 1);
    w.put(IDENTITY, receipt.to_string());
    w.refused(
        &["bus-replay", "--identity", IDENTITY, BUS, "--plan", PLAN],
        1,
    );
    let receipt: Value = serde_json::from_slice(&original).unwrap();
    w.put(IDENTITY, serde_json::to_vec_pretty(&receipt).unwrap());
    assert_eq!(w.invoke(&REPLAY)["recording"], receipt);
    w.put(IDENTITY, original);
    let bus = fs::File::options().write(true).open(w.path(BUS)).unwrap();
    bus.set_len(bus.metadata().unwrap().len() - 1).unwrap();
    w.refused(&REPLAY, 1);
    w.refused(&["bus-replay", BUS], 2);
}

#[test]
#[ignore = "requires Linux research binary"]
fn refuse_bad_requests_and_preserve_existing_files() {
    let w = Work::compatibility(&guest());
    w.refused(&["run", "--fields", "0", CART], 2);
    w.put(PLAN, "not a plan");
    w.refused(
        &[
            "run", "--fields", "1", "--record", RECORD, CART, "--plan", PLAN,
        ],
        1,
    );
    assert!(!w.path(RECORD).exists());
    fs::create_dir(w.path(RECORD)).unwrap();
    w.put(BUS, b"previous run");
    w.refused(&["run", "--fields", "1", "--record", RECORD, CART], 1);
    assert_eq!(w.bytes(BUS), b"previous run");
    assert!(!w.path(IDENTITY).exists());
    symlink(w.path(RECORD), w.path("alias")).unwrap();
    w.refused(&["run", "--fields", "1", "--record", "alias", CART], 1);
    assert!(w.path("alias").is_symlink());
    assert_eq!(w.bytes(BUS), b"previous run");
}

#[test]
#[ignore = "requires Linux research binary"]
fn an_idle_wait_and_a_stalled_exception_are_distinct() {
    let w = Work::compatibility(&[0x1000_ffff, 0].repeat(8));
    let run = w.invoke(&[
        "run",
        "--fields",
        "2",
        "--share-by-request",
        "--record",
        RECORD,
        CART,
    ]);
    let [stop, idle] = array(&run["report"]["fields"]) else {
        panic!()
    };
    assert!(stop["event_tick"].is_null());
    assert!(idle["event_tick"].is_null());
    assert_eq!(idle["at"], stop["at"]);
    assert_eq!(
        run["share_by_request"],
        json!([
            {"request": 0, "share": run["share"]},
            {"request": 1, "share": {"compiled": 0, "interpreted": 0,
                "stepped_inside": 0, "stepped_outside": 0, "by_word": 0}},
        ])
    );
    let duration = n(&stop["ticks"]) - n(&run["report"]["takeover_ticks"]);
    let replay = w.invoke(&REPLAY);
    assert_eq!(
        total(&replay, &["interpreted", "stepped"]),
        n(&stop["at"]["retired"])
    );
    assert!(n(&stop["at"]["retired"]) < duration);
    // A reserved function at the exception vector delivers forever.
    let mut code = vec![0x4080_6000, 0x3c08_a000];
    code.extend(store(8, 0x180, 5));
    code.push(5);
    code.extend([0; 16]);
    w.put(CART, image(&code));
    let error = w.refused(&["run", "--fields", "1", "--record", "stalled", CART], 1);
    assert!(error.starts_with("cartridge stalled at "), "{error}");
    assert!(!w.path("stalled/identity.json").exists());
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn a_drawing_guest_needs_discarded_draws() {
    // Fill eight RGBA16 pixels and keep the previous word in s0.
    let commands = [
        0x3f10_0003,
        0x0020_0000,
        0x3e00_0000,
        0x0021_0000,
        0x2d00_0000,
        0x0001_0008,
        0x2f30_0000,
        0,
        0x3700_0000,
        0x4321_5678,
        0x3600_c004,
        0,
        0x2900_0000,
        0,
    ];
    let mut code = vec![lui(15, 0xa020)];
    code.extend(store(15, 0, 0x1234_1235));
    code.push(lui(14, 0xa010));
    for (i, word) in commands.into_iter().enumerate() {
        code.extend(store(14, 4 * i as i32, word));
    }
    code.push(lui(13, 0xa410));
    code.extend(store(13, 0, 0x10_0000));
    code.extend(store(13, 4, 0x10_0000 + 4 * commands.len() as u32));
    code.extend([
        lw(12, 0x0c, 13),
        andi(12, 12, 0x100),
        bne(12, 0, -3),
        0,
        lw(16, 0, 15),
    ]);
    code.extend(guest());
    let w = Work::compatibility(&code);
    assert!(
        w.refused(&["run", "--fields", "2", CART], 1)
            .contains("UnsupportedAddress")
    );
    let control = w.invoke(&[
        "run",
        "--fields",
        "2",
        CART,
        "--discard-draws",
        "--record",
        RECORD,
    ]);
    let report = &control["report"];
    assert_eq!(report["draws_discarded"], true);
    assert_eq!(report["cpu"]["gpr"][16], 0x1234_1235);
    assert_eq!(report["cpu"]["gpr"][21], 4);
    let built = w.invoke(&[
        "run",
        "--fields",
        "2",
        CART,
        "--discard-draws",
        "--plan",
        PLAN,
    ]);
    assert_eq!(built["report"], *report);
    assert!(n(&built["share"]["compiled"]) > 0);
    assert_eq!(
        total(&w.invoke(&REPLAY), &["interpreted", "stepped"]),
        n(&report["fields"][1]["at"]["retired"])
    );
}

#[test]
#[ignore = "requires Linux research binary"]
fn draws_submitted_by_the_rsp_are_discarded() {
    let scene = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../pinch64-headless/tests/fixtures/libdragon-rdp-scene/rdpscene.z64"
    );
    let w = Work::new();
    assert!(
        w.refused(&["run", "--fields", "4", scene], 1)
            .contains("RspUnsupportedInstruction")
    );
    let report = &w.invoke(&[
        "run",
        "--fields",
        "4",
        scene,
        "--discard-draws",
        "--record",
        RECORD,
    ])["report"];
    assert_eq!(
        w.invoke(&["run", "--fields", "4", scene, "--discard-draws"])["report"],
        *report
    );
    let replay = w.invoke(&REPLAY);
    assert_eq!(replay["checkpoints"], 4);
    assert_eq!(
        total(&replay, &["interpreted", "stepped"]),
        n(&report["fields"][3]["at"]["retired"])
    );
}

// Read the controller reply into s1, EEPROM bytes 1..5 into s2 and a
// word stored above 4 MiB into s3. Return the start of the poll loop.
pub(super) fn console_read() -> (Vec<u32>, i32) {
    let mut si = [0; 16];
    si[..6].copy_from_slice(&[
        0xff01_0401,
        0xffff_ffff,
        0x0000_0002,
        0x0804_00ff,
        0xffff_ffff,
        0xffff_fffe,
    ]);
    si[15] = 1;
    let mut code = program_vi(None);
    code.push(lui(15, 0xa050));
    code.extend(store(15, 0, 0x5a5a_1234));
    code.extend([
        lw(19, 0, 15),
        lui(13, 0xa480),
        lui(14, 0xa010),
        lui(11, 0x10),
        lui(10, 0x1fc0),
        ori(10, 10, 0x7c0),
    ]);
    let top = code.len() as i32;
    for (i, word) in si.into_iter().enumerate() {
        code.extend(store(14, 4 * i as i32, word));
    }
    for off in [0x10, 4] {
        code.extend([
            sw(11, 0, 13),
            sw(10, off, 13),
            lw(12, 0x18, 13),
            andi(12, 12, 3),
            bne(12, 0, -3),
            0,
        ]);
    }
    code.extend([lw(17, 4, 14), lw(18, 16, 14)]);
    (code, top)
}

fn console() -> Vec<u32> {
    let (mut code, top) = console_read();
    code.extend(branch_back(&code, top));
    code
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn the_run_holds_the_input_and_boots_with_the_save_and_memory() {
    let w = Work::compatibility(&console());
    let mut cart = w.bytes(CART);
    cart[0x3c..0x40].copy_from_slice(b"ED\0\x10");
    w.put(CART, &cart);
    let mut save = [0u8; 512];
    save[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
    w.put("save", save);
    w.put("script", "0 0x0 0 0\n12 0x8000 5 -3\n");
    let extra = ["--input", "script", "--save", "save", "--expansion-pak"];
    let run = |fields: &str, options: &[&str]| {
        let mut args = vec!["run", "--fields", fields];
        args.extend_from_slice(options);
        args.push(CART);
        let result = w.invoke(&args);
        let report = &result["report"];
        let registers = [17, 18, 19].map(|i| n(&report["cpu"]["gpr"][i]) as u32);
        (report.clone(), registers)
    };
    let (report, bare) = run("2", &[]);
    assert!(report.get("launch").is_none());
    assert_eq!(bare[0], 0);
    assert_ne!(bare[2], 0x5a5a_1234);
    assert_eq!(run("2", &extra).1, [0, 0x0203_0405, 0x5a5a_1234]);
    let (report, held) = run("20", &[&extra[..], &["--record", RECORD]].concat());
    assert_eq!(held, [0x8000_05fd, 0x0203_0405, 0x5a5a_1234]);
    assert_eq!(
        report["launch"],
        json!({"save_sha256":hash(&w.path("save")),"input_sha256":hash(&w.path("script")),"expansion_pak":true})
    );
    assert_eq!(
        run("20", &[&extra[..], &["--plan", PLAN]].concat()).0,
        report
    );
    assert_eq!(w.invoke(&REPLAY)["checkpoints"], 20);
    // Input request 12 appears during the thirteenth field.
    assert_eq!(run("12", &extra).1[0], 0);
    assert_eq!(run("13", &extra).1[0], 0x8000_05fd);
    let refuse = [&["run", "--fields", "20"][..], &extra, &[CART]].concat();
    for (input, reason) in [
        ("0 0x0 0 0\nend 5\n", "ends before the run"),
        (&format!("program {}\n", "0".repeat(64)), "is for program"),
        ("start boot\n", "this run"),
        ("0 0x0\n", "line 1"),
    ] {
        w.put("script", input);
        assert!(w.refused(&refuse, 1).contains(reason));
    }
    cart[0x3f] |= 1; // with a clock
    w.put(CART, cart);
    w.put("script", "start boot\n");
    assert!(w.refused(&refuse, 1).contains("clock"));
    w.put("save", [0; 511]);
    assert!(
        w.refused(&["run", "--fields", "2", "--save", "save", CART], 1)
            .to_lowercase()
            .contains("save")
    );
}

#[test]
#[ignore = "requires Linux research binary"]
fn stop_during_live_execution_gives_no_receipt() {
    let w = Work::compatibility(&[&[0xbd12_0000][..], &[0; 15]].concat());
    w.refused(&["run", "--fields", "1", CART, "--record", RECORD], 1);
    assert!(w.path(BUS).is_file());
    assert!(!w.path(IDENTITY).exists());
}
