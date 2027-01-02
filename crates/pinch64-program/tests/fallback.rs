// SPDX-License-Identifier: GPL-3.0-or-later

//! Independently authored symbols, instructions and trusted intervals.
//! Pin the pre-migration map and plan digests: even a change to formatting
//! or final newlines would invalidate earlier private receipts.

use pinch64_program::{
    BuildOptions, CodeMap, FALLBACK_LIMIT, Fallback, RetireRecord, Sweep, digest, rebuild,
};
use serde_json::{Value, json};
use std::{fs, process::Command};

const ROM: usize = 0x1000;
const BASE: u32 = 0x8000_1000;
const MAP: &str = "501a3ffd61123029a78758c284d3b47fdcb2ae5ae7327254d5c96eb959683ca0";
const PLAN: &str = "2cac2a39071f630cfdbbc7d847f8a7218902633ec176012f6f7abd61e7ae28bd";
const SECOND_MAP: &str = "510461a840c062ef20f01c7b4f4b1b3431eb5464c05c4ddfb593eb713bb82ead";
const SECOND_PLAN: &str = "e333dcd6d8187058097209620a5df4e685733402dead06d1280b4bd1a3ab0c53";

fn function(i: u32) -> impl Iterator<Item = (u32, u32)> {
    [
        0x2402_0000 + i,
        0x2443_0000 + i,
        0x2464_0000 + i,
        0x2485_0000 + i,
        0x24a6_0000 + i,
        0x24c7_0000 + i,
        0x03e0_0008,
        0x24e8_0000 + i,
    ]
    .into_iter()
    .enumerate()
    .map(move |(n, w)| (BASE + 256 * i + 4 * n as u32, w))
}

fn image() -> Vec<u8> {
    let mut bytes = vec![0; ROM + 2 * 256 + 32 + 0x200];
    bytes[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    for (pc, w) in (0..3).flat_map(function) {
        let off = ROM + (pc - BASE) as usize;
        bytes[off..off + 4].copy_from_slice(&w.to_be_bytes());
    }
    bytes
}

fn record(functions: std::ops::Range<u32>) -> Value {
    let words: Vec<_> = functions
        .flat_map(function)
        .map(|(pc, w)| (pc, w, 1))
        .collect();
    json!({"format":"pinch64-retire-record","version":1,"cartridge_sha256":digest(&image()),
        "from_request":0,"requests":1,"retired":words.len(),"idle_skipped":0,"instructions":words,"call_targets":[]})
}

fn parse(value: &Value) -> RetireRecord {
    RetireRecord::parse(value.to_string().as_bytes()).unwrap()
}

fn capture(next: Option<u32>, loss: u64) -> (Value, Value) {
    let mut words = vec![(BASE, 0x2402_0000, 2, 5, 0)];
    if let Some(index) = next {
        words.extend(function(index).map(|(pc, w)| (pc, w, 3, 0, 1)));
    }
    let pairs = words.len() as u64 - 1;
    let share = json!({"compiled":20,"by_word":1,"interpreted":2+pairs*3+loss,
        "stepped_inside":5,"stepped_outside":pairs});
    let last = json!({"at":{"retired":27+pairs*4+loss,"faults":1},"event_tick":null,"ticks":1200});
    let rom = digest(&image());
    let timing = json!({"name":"fast","version":8,"costs":{
        "slice_ticks":3072,"idle_slice_ticks":24576,"burst_instruction_ticks":1,"line_fill_ticks":44,"rsp_half_ticks":3}});
    let report = json!({"rom_sha256":rom,"state_digest":"c".repeat(64),"timing":timing,
        "drawing_percent":100,"takeover_ticks":100,"fields":[{"at":{"retired":1,"faults":0},
            "event_tick":149,"ticks":150},last],
        "cpu":{"time":1200,"gpr":vec![0;32]},"rsp":{"compiled":0,"interpreted":0}});
    let inputs = json!({"rom_sha256":rom,"runtime_sha256":"f".repeat(64),"derived_image_sha256":null,
        "map_sha256":MAP,"plan_sha256":PLAN});
    let data = json!({"format":"pinch64-native-fallback","version":1,"inputs":inputs,
        "interval":{"takeover_ticks":100,"requests":2,"events":1,"last":last,"state_digest":"c".repeat(64)},
        "timing":timing,"drawing_percent":100,"limit":words.len(),"words":words,
        "share":share,"observations_complete":loss==0,"dropped":[loss,0,0],"unknown":[0,0,0],
        "unrepresentable":[0,0,0],"call_targets":[],"idle_ticks":302,"idle_budget":10});
    let receipt = json!({"inputs":inputs,"pairs":words.len(),"observations_complete":loss==0,
        "sha256":digest(data.to_string().as_bytes())});
    (
        data,
        json!({"report":report,"share":share,"fallback":receipt,"thread_cpu_ns":null}),
    )
}

fn evidence(data: &Value, run: &Value) -> Fallback {
    let words = serde_json::to_vec(data).unwrap();
    let mut run = run.clone();
    run["fallback"]["sha256"] = json!(digest(&words));
    Fallback {
        words,
        run,
        memory: None,
    }
}

fn replay(file: Fallback) -> Option<(String, Value)> {
    rebuild(
        vec![parse(&record(0..1))],
        &image(),
        BuildOptions {
            derived_image: false,
            sweep: Sweep::Off,
        },
        [Ok(file)],
        None,
    )
    .ok()
}

#[test]
fn fallback_needs_retirements_in_each_original_and_the_held_out_route() {
    let options = BuildOptions {
        derived_image: false,
        sweep: Sweep::Off,
    };
    let mut empty = record(0..0);
    empty["version"] = json!(2);
    empty["idle"] = json!([]);
    let originals = || vec![parse(&record(0..1)), parse(&empty)];
    // Plain map construction merges contributors before checking the total.
    let (map, _) = pinch64_program::build(&originals(), &image(), options).unwrap();
    assert_eq!(digest(map.as_bytes()), MAP);
    let (data, run) = capture(Some(1), 0);
    let replay = |records, holdout| {
        rebuild(
            records,
            &image(),
            options,
            [Ok(evidence(&data, &run))],
            holdout,
        )
    };
    let extra_original = replay(originals(), None);
    let held_out = replay(vec![parse(&record(0..1))], Some(&parse(&empty)));
    assert!(
        extra_original.is_err() && held_out.is_err(),
        "accepted empty original={}, accepted empty holdout={}",
        extra_original.is_ok(),
        held_out.is_ok()
    );
    for error in [extra_original.unwrap_err(), held_out.unwrap_err()] {
        assert!(
            error.to_string().contains("no retired instruction"),
            "{error}"
        );
    }
}

#[test]
fn rehashed_corruption_still_fails_the_inner_contract() {
    let (original, run) = capture(Some(1), 0);
    assert!(replay(evidence(&original, &run)).is_some());
    let mut reversed = original["words"].as_array().unwrap().clone();
    reversed.reverse();
    let mut duplicate = original["words"].as_array().unwrap().clone();
    duplicate.push(duplicate.last().unwrap().clone());
    for (key, value) in [
        ("/version", json!(true)),
        ("/format", json!("pinch64-retire-record")),
        ("/words", json!(reversed)),
        ("/words", json!(duplicate)),
        ("/words", json!(&original["words"].as_array().unwrap()[..8])),
        ("/limit", json!(8)),
        ("/limit", json!(262145)),
        ("/limit", json!(0)),
        ("/idle_ticks", json!(9)),
        ("/idle_ticks", json!(1101)),
        ("/idle_budget", json!(-1)),
        ("/unknown", json!([0, 0])),
        ("/unrepresentable", json!([true, 0, 0])),
        ("/dropped", json!([18446744073709551616.0, 0, 0])),
        ("/call_targets", json!([[BASE, 0x2402_0000]])),
        ("/observations_complete", json!(1)),
        ("/share/by_word", json!(true)),
        ("/inputs/runtime_sha256", json!("1".repeat(64))),
        ("/timing/version", json!(2)),
        ("/timing/version", json!(3)),
        ("/timing/version", json!(4)),
        ("/timing/version", json!(6)),
        ("/timing/version", json!(7)),
        ("/timing/version", json!(9)),
        ("/timing/version", json!(true)),
        ("/drawing_percent", json!(99)),
        ("/interval/requests", json!(1)),
        ("/interval/events", json!(2)),
        ("/interval/takeover_ticks", json!(101)),
        ("/interval/last", run["report"]["fields"][0].clone()),
        ("/interval/state_digest", json!("a".repeat(64))),
    ] {
        let mut data = original.clone();
        *data.pointer_mut(key).unwrap() = value;
        assert!(replay(evidence(&data, &run)).is_none(), "{key}");
    }
    let mut extra = original.clone();
    extra["more"] = json!(1);
    assert!(replay(evidence(&extra, &run)).is_none());
    for row in [
        json!([BASE + 1, 0, 2, 5, 0]),
        json!([BASE, -1, 2, 5, 0]),
        json!([BASE, 0, 5, 2, 0]),
        json!([BASE, 0, 2, 5, false]),
        json!([BASE, 0, 0, 0, 0]),
        json!([BASE, 0, 2, 5]),
        json!([BASE, 0, 2.0, 5, 0]),
        json!([BASE, 0, 18446744073709551616.0, 5, 0]),
    ] {
        let mut data = original.clone();
        data["words"][0] = row;
        assert!(replay(evidence(&data, &run)).is_none());
    }
    for words in [
        vec![0xff],
        b"{".to_vec(),
        format!("{{\"version\":1,{}", &original.to_string()[1..]).into_bytes(),
    ] {
        let mut run = run.clone();
        run["fallback"]["sha256"] = json!(digest(&words));
        assert!(
            replay(Fallback {
                words,
                run,
                memory: None
            })
            .is_none()
        );
    }
}

#[test]
fn agreement_alone_cannot_authorize_wrong_timing_totals_or_identity() {
    for key in [
        "plan_sha256",
        "map_sha256",
        "rom_sha256",
        "derived_image_sha256",
        "runtime_sha256",
    ] {
        let (mut data, mut run) = capture(Some(1), 0);
        data["inputs"][key] = if key == "runtime_sha256" {
            json!("")
        } else {
            json!("3".repeat(64))
        };
        run["fallback"]["inputs"] = data["inputs"].clone();
        assert!(replay(evidence(&data, &run)).is_none());
    }
    for (key, value) in [
        ("by_word", json!(21)),
        ("compiled", json!(21)),
        ("compiled", json!(20.0)),
    ] {
        let (mut data, mut run) = capture(Some(1), 0);
        data["share"][key] = value;
        run["share"] = data["share"].clone();
        assert!(replay(evidence(&data, &run)).is_none());
    }
    let (mut data, mut run) = capture(Some(1), 0);
    data["timing"]["costs"]["line_fill_ticks"] = json!(45);
    run["report"]["timing"] = data["timing"].clone();
    assert!(replay(evidence(&data, &run)).is_none());
    for (key, value) in [
        ("/fallback", json!({})),
        ("/report", json!(false)),
        ("/fallback/pairs", json!(true)),
        ("/report/fields/0/ticks", json!(99)),
        ("/report/fields/0/at/retired", json!(1000)),
        ("/report/fields/0/at/faults", json!(2)),
        ("/report/fields/0/event_tick", json!(151)),
        ("/report/cpu/time", json!(1201)),
    ] {
        let (data, mut run) = capture(Some(1), 0);
        *run.pointer_mut(key).unwrap() = value;
        assert!(replay(evidence(&data, &run)).is_none(), "{key}");
    }
    let (data, run) = capture(Some(1), 0);
    let mut file = evidence(&data, &run);
    file.words.push(b' ');
    assert!(replay(file).is_none());
}

#[test]
fn partial_record_stays_partial_without_fabricating_calls() {
    let (mut data, run) = capture(Some(1), 90);
    assert!(RetireRecord::parse(data.to_string().as_bytes()).is_err());
    let (text, s) = replay(evidence(&data, &run)).unwrap();
    assert!(s["fallback"]["holdout"].is_null());
    let step = &s["fallback"]["steps"][0];
    assert_eq!(step["partial"], true);
    assert_eq!(step["paths"]["dropped"]["interpreted"], 90);
    assert_eq!(
        step["paths"]["mapped_built"],
        json!({"interpreted":2,"stepped_inside":5,"stepped_outside":0})
    );
    assert_eq!(step["observed"]["gained"], json!({"exact":32,"masked":0}));
    assert_eq!(step["observed"]["retired"], 39);
    assert_eq!(step["selected_pairs"], 8);
    assert_eq!(digest(text.as_bytes()), SECOND_MAP);
    assert_eq!(s["functions"]["call"], 0);
    assert_eq!(s["functions"]["retired"], 2);
    data["limit"] = json!(10);
    assert!(replay(evidence(&data, &run)).is_none());
}

#[test]
fn no_work_only_when_known() {
    let (data, run) = capture(None, 1);
    assert!(replay(evidence(&data, &run)).is_none());
    let (mut data, mut run) = capture(None, 0);
    for empty in [false, true] {
        if empty {
            data["words"] = json!([]);
            data["share"]["compiled"] = json!(27);
            data["share"]["interpreted"] = json!(0);
            data["share"]["stepped_inside"] = json!(0);
            run["share"] = data["share"].clone();
            run["fallback"]["pairs"] = json!(0);
        }
        let (text, s) = replay(evidence(&data, &run)).unwrap();
        assert_eq!(s["fallback"]["steps"][0]["selected_pairs"], 0);
        assert_eq!(digest(text.as_bytes()), MAP);
    }
}

#[test]
fn ordered_rebuild_checks_derived_image_runtime_and_whole_route_holdout() {
    let mut derived = image();
    derived.extend([0; 16]);
    let evidence_for = |i: u32, runtime: &str| {
        let (mut data, mut run) = capture(Some(i), 0);
        if i == 2 {
            data["inputs"]["map_sha256"] = json!(SECOND_MAP);
            data["inputs"]["plan_sha256"] = json!(SECOND_PLAN);
        }
        data["inputs"]["runtime_sha256"] = json!(runtime.repeat(64));
        data["inputs"]["derived_image_sha256"] = json!(digest(&derived));
        run["fallback"]["inputs"] = data["inputs"].clone();
        evidence(&data, &run)
    };
    let first = || evidence_for(1, "f");
    let second = || evidence_for(2, "f");
    let options = BuildOptions {
        derived_image: true,
        sweep: Sweep::Off,
    };
    let run = |a, b, data: &[u8], fixed: &Value| {
        rebuild(
            vec![parse(&record(0..1))],
            data,
            options,
            [Ok(a), Ok(b)],
            Some(&parse(fixed)),
        )
    };
    let fixed = record(0..3);
    assert!(run(second(), first(), &derived, &fixed).is_err());
    assert!(run(first(), second(), &image(), &fixed).is_err());
    assert!(run(first(), evidence_for(2, "e"), &derived, &fixed).is_err());
    let mut wrong = fixed.clone();
    wrong["cartridge_sha256"] = json!("7".repeat(64));
    assert!(run(first(), second(), &derived, &wrong).is_err());
    let (_, s) = run(first(), second(), &derived, &fixed).unwrap();
    let outcome = &s["fallback"];
    assert_eq!(outcome["steps"][0]["selected_pairs"], 8);
    assert_eq!(outcome["steps"][1]["selected_pairs"], 8);
    assert_eq!(outcome["holdout"]["gained"], json!({"exact":16,"masked":0}));
    assert_eq!(outcome["holdout"]["after"], json!({"exact":24,"masked":0}));
}

/// Function 5 runs, but only the run's own memory holds it.
fn unpacked() -> (Vec<u8>, Value, Value) {
    let mut memory = vec![0; 0x2000];
    for (pc, w) in function(5) {
        let at = (pc & 0x1fff_ffff) as usize;
        memory[at..at + 4].copy_from_slice(&w.to_be_bytes());
    }
    let (data, mut run) = capture(Some(5), 0);
    run["fallback"]["memory_sha256"] = json!(digest(&memory));
    (memory, data, run)
}

#[test]
fn memory_of_the_run_places_code_that_the_cartridge_lacks() {
    let (memory, data, run) = unpacked();
    let (cartridge_only, plain) = capture(Some(5), 0);
    let (text, s) = replay(evidence(&cartridge_only, &plain)).unwrap();
    assert_eq!(digest(text.as_bytes()), MAP);
    assert_eq!(s["fallback"]["steps"][0]["observed"]["gained"]["exact"], 0);

    let with = |data: &Value, run: &Value| Fallback {
        memory: Some(memory.clone()),
        ..evidence(data, run)
    };
    let (text, s) = replay(with(&data, &run)).unwrap();
    let step = &s["fallback"]["steps"][0];
    assert_eq!(step["observed"]["gained"], json!({"exact":32,"masked":0}));
    assert_eq!(step["observed"]["lost"], json!({"exact":0,"masked":0}));
    let whole = [image(), memory.clone()].concat();
    assert_eq!(s["image_sha256"], digest(&whole));
    let map = CodeMap::parse(text.as_bytes()).unwrap();
    let (plan, _) = map.plan(&whole).unwrap();
    let words: Vec<_> = function(5).map(|(_, w)| format!("{w:08x}")).collect();
    let line = format!("{:08x} {}", BASE + 256 * 5, words.join(","));
    assert!(plan.lines().any(|l| l == line), "{plan}");

    // The next run names the image with the memory in it. It has nothing new.
    let (mut later, mut next) = capture(None, 0);
    for (key, value) in [
        ("derived_image_sha256", digest(&whole)),
        ("map_sha256", digest(text.as_bytes())),
        ("plan_sha256", digest(plan.as_bytes())),
    ] {
        later["inputs"][key] = json!(value);
    }
    next["fallback"]["inputs"] = later["inputs"].clone();
    let options = BuildOptions {
        derived_image: false,
        sweep: Sweep::Off,
    };
    let both = |later: &Value, next: &Value| {
        rebuild(
            vec![parse(&record(0..1))],
            &image(),
            options,
            [Ok(with(&data, &run)), Ok(evidence(later, next))],
            None,
        )
    };
    assert_eq!(both(&later, &next).unwrap().0, text);
    later["inputs"]["derived_image_sha256"] = Value::Null;
    next["fallback"]["inputs"] = later["inputs"].clone();
    assert!(both(&later, &next).is_err());
}

#[test]
fn memory_also_places_words_that_the_seed_already_had() {
    let (memory, _, _) = unpacked();
    let mut seed = record(0..1);
    let words = seed["instructions"].as_array_mut().unwrap();
    words.extend(function(5).map(|(pc, w)| json!([pc, w, 1])));
    seed["retired"] = json!(words.len());
    let (data, mut run) = capture(None, 0);
    run["fallback"]["memory_sha256"] = json!(digest(&memory));
    let file = Fallback {
        memory: Some(memory),
        ..evidence(&data, &run)
    };
    let options = BuildOptions {
        derived_image: false,
        sweep: Sweep::Off,
    };
    let (_, s) = rebuild(vec![parse(&seed)], &image(), options, [Ok(file)], None).unwrap();
    assert_eq!(s["fallback"]["steps"][0]["selected_pairs"], 0);
    let original = &s["fallback"]["original"][0];
    assert_eq!(original["before"], json!({"exact":8,"masked":0}));
    assert_eq!(original["after"], json!({"exact":16,"masked":0}));
}

#[test]
fn memory_needs_the_receipt_of_its_own_run() {
    let (memory, data, run) = unpacked();
    let try_with = |run: &Value, memory: Option<&[u8]>| {
        replay(Fallback {
            memory: memory.map(<[u8]>::to_vec),
            ..evidence(&data, run)
        })
        .is_some()
    };
    assert!(try_with(&run, Some(&memory)));
    assert!(!try_with(&run, None));
    let mut changed = memory.clone();
    changed[0] ^= 1;
    assert!(!try_with(&run, Some(&changed)));
    let mut unnamed = run.clone();
    unnamed["fallback"]
        .as_object_mut()
        .unwrap()
        .remove("memory_sha256");
    assert!(!try_with(&unnamed, Some(&memory)));
    assert!(try_with(&unnamed, None));
    for bad in [&memory[..0], &memory[..0x1ffe]] {
        let mut run = run.clone();
        run["fallback"]["memory_sha256"] = json!(digest(bad));
        assert!(!try_with(&run, Some(bad)));
    }
}

#[test]
fn cli_checks_size_privacy_and_publishes_once_without_replacing_a_link() {
    let tmp = tempfile::tempdir().unwrap();
    let path = |name: &str| tmp.path().join(name);
    let (data, run) = capture(Some(1), 0);
    fs::write(path("private-image"), image()).unwrap();
    fs::write(path("private-record"), record(0..1).to_string()).unwrap();
    fs::write(path("private-run"), run.to_string()).unwrap();
    fs::write(path("private-memory"), [0; 16]).unwrap();
    let invoke_with = |more: &[&str], want: i32| {
        let output = Command::new(env!("CARGO_BIN_EXE_pinch64-program"))
            .current_dir(tmp.path())
            .args([
                "map-build",
                "--no-sweep",
                "--fallback-record",
                "private-words",
                "private-run",
                "--out",
                "private-map",
                "private-image",
                "private-record",
            ])
            .args(more)
            .output()
            .unwrap();
        let err = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(want), "{err}");
        assert!(!err.contains("private") && !err.contains(MAP));
        if want == 2 {
            assert!(output.stdout.is_empty());
        }
        err
    };
    let invoke = |want| invoke_with(&[], want);
    fs::File::create(path("private-words"))
        .unwrap()
        .set_len(FALLBACK_LIMIT as u64 + 1)
        .unwrap();
    assert!(invoke(2).contains("larger than"));
    fs::write(path("private-words"), data.to_string()).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(path("missing"), path("private-map")).unwrap();
        invoke(2);
        assert!(path("private-map").is_symlink() && !path("missing").exists());
        fs::remove_file(path("private-map")).unwrap();
    }
    // This run's receipt names no memory.
    let extra = invoke_with(&["--fallback-memory", "private-memory"], 2);
    assert!(extra.contains("no fallback record"), "{extra}");
    assert!(!path("private-map").exists());
    invoke(0);
    invoke(2);
    assert_eq!(digest(&fs::read(path("private-map")).unwrap()), SECOND_MAP);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(path("private-map"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}
