// SPDX-License-Identifier: GPL-3.0-or-later

mod support;

use anyhow::Result;
use pinch64_artifacts::digest;
use pinch64_route::{ComparisonOptions, audio, compare, frames, save, thread};
use serde_json::{Value, json};
use support::{END, LOG, RESUME, START, report, saves};

fn judged(a: &Value, b: &Value, options: ComparisonOptions) -> Value {
    serde_json::to_value(compare(a, b, options).unwrap()).unwrap()
}

/// A v2 report without a timing history can compare actions even when no
/// field log was retained. Build matches in file order, including ties.
fn marks(requests: &[u64]) -> Value {
    let mut run = report();
    run.as_object_mut().unwrap().remove("fields");
    run["route"]["actions"] = Value::Array(requests.iter().enumerate().map(|(i,r)| {
        json!({"name":format!("action-{i}"),"kind":"mark","status":"matched","armed_request":0,
            "request":r,"last_request":r,"ticks":r*100,"distance":0})
    }).collect());
    run
}

#[test]
fn align_by_reference_time_and_keep_both_inclusive_window_edges() {
    let a = marks(&[120, 20, 80, 80]);
    let opts = ComparisonOptions {
        align: Some("action-2"),
        ..Default::default()
    };
    for (last, pass) in [(109, false), (110, true), (170, true), (171, false)] {
        let b = marks(&[last, 25, 100, 100]);
        let result = judged(&a, &b, opts);
        assert_eq!(result["alignment"]["offset"], 20);
        assert_eq!(result["counts"]["not_judged"], 1);
        assert_eq!(result["counts"]["judged"], 2);
        assert_eq!(result["actions"][1]["verdict"], "not_judged");
        assert_eq!(result["actions"][3]["verdict"], "within");
        assert_eq!(result["verdict"] == "pass", pass);
    }
    assert_eq!(
        judged(&a, &a, Default::default())["alignment"]["name"],
        "action-1"
    );
    let last = ComparisonOptions {
        align: Some("action-0"),
        ..opts
    };
    assert_eq!(judged(&a, &a, last)["failures"], json!(["nothing_judged"]));
    let invalid = ComparisonOptions {
        align: Some("private-absent"),
        ..opts
    };
    assert!(compare(&a, &a, invalid).is_err());
}

#[test]
fn earlier_accepts_speed_without_accepting_reordering_or_matches_at_arming() {
    let a = marks(&[2, 90, 110]);
    let b = marks(&[2, 50, 60]);
    let opts = ComparisonOptions {
        earlier: true,
        ..Default::default()
    };
    assert_eq!(judged(&a, &b, opts)["counts"]["earlier"], 2);
    assert_eq!(judged(&a, &b, opts)["verdict"], "pass");
    assert_eq!(
        judged(&a, &b, Default::default())["failures"],
        json!(["outside_window"])
    );
    let mut early = marks(&[2, 60, 50]);
    early["route"]["actions"][2]["armed_request"] = json!(50);
    assert_eq!(
        judged(&a, &early, opts)["failures"],
        json!(["order_changed", "earlier_at_arming"])
    );
    early["route"]["actions"][0]["armed_request"] = json!(2);
    assert_eq!(
        judged(&a, &early, opts)["failures"][0],
        "alignment_at_arming"
    );
}

#[test]
fn inversion_counts_agree_with_all_pairs_including_ties_on_either_side() {
    let base = [1, 5, 3, 5, 8, 4, 5];
    let a = marks(&base);
    for seed in 0..64u64 {
        let candidate =
            std::array::from_fn::<_, 7, _>(|i| 1 + ((seed >> (i % 4)) + i as u64 * 3) % 7);
        let b = marks(&candidate);
        let mut inversions = 0;
        for i in 0..base.len() {
            for j in 0..base.len() {
                if base[i] < base[j] && candidate[i] > candidate[j] {
                    inversions += 1;
                }
            }
        }
        let result = judged(&a, &b, Default::default());
        assert_eq!(result["counts"]["order_inversions"], inversions);
        assert_eq!(result["order_pair"].is_null(), inversions == 0);
        assert_eq!(result["verdict"], "pass");
    }
}

#[test]
fn a_candidate_miss_is_scored_and_inconsistent_or_unarmed_actions_are_refused() {
    let a = marks(&[5, 10, 11]);
    let mut b = a.clone();
    b["route"]["status"] = json!("mark_missed");
    b["route"]["actions"][1] =
        json!({"name":"action-1","kind":"mark","armed_request":0,"status":"missed"});
    assert_eq!(
        judged(&a, &b, Default::default())["failures"],
        json!(["not_reached"])
    );
    assert_eq!(
        judged(&b, &a, Default::default())["failures"],
        json!(["reference_not_completed", "reference_missing"])
    );
    let opts = ComparisonOptions {
        align: Some("action-1"),
        ..Default::default()
    };
    assert_eq!(
        judged(&a, &b, opts)["failures"],
        json!(["alignment_unmatched"])
    );
    b["route"]["status"] = json!("completed");
    assert!(compare(&a, &b, Default::default()).is_err());

    let mut staged = a.clone();
    staged["route"]["actions"][0]["kind"] = json!("wait");
    staged["route"]["actions"][0]["last_request"] = json!(7);
    let mut valid = staged.clone();
    for i in [1, 2] {
        valid["route"]["actions"][i]["armed_request"] = json!(8);
    }
    assert!(compare(&valid, &valid, Default::default()).is_ok());
    assert!(compare(&staged, &staged, Default::default()).is_err());
    let mut timeout = staged;
    timeout["route"]["actions"][0] =
        json!({"name":"action-0","kind":"wait","armed_request":0,"status":"timed_out"});
    timeout["route"]["status"] = json!("wait_timed_out");
    assert!(compare(&valid, &timeout, Default::default()).is_err());
    for i in [1, 2] {
        timeout["route"]["actions"][i] = json!({"name":format!("action-{i}"),"kind":"mark","armed_request":null,"status":"not_armed"});
    }
    assert_eq!(
        judged(&valid, &timeout, Default::default())["failures"],
        json!([
            "candidate_wait_timed_out",
            "alignment_unmatched",
            "not_reached"
        ])
    );
}

#[test]
fn route_identity_types_and_order_survive_the_same_actions_exception() {
    let a = report();
    let mut b = a.clone();
    b["route"]["sha256"] = json!("9".repeat(64));
    b["input"]["route_sha256"] = b["route"]["sha256"].clone();
    b["renderer"] = json!("second");
    b["render_scale"] = json!(2);
    b["vi_gamma_dither"] = json!(false);
    assert!(compare(&a, &b, Default::default()).is_err());
    let opts = ComparisonOptions {
        same_actions: true,
        ..Default::default()
    };
    let result = judged(&a, &b, opts);
    assert_eq!(result["route_files_differ"], true);
    assert_eq!(
        result["setup_differences"],
        json!(["render_scale", "vi_gamma_dither", "renderer"])
    );
    assert_eq!(result["verdict"], "pass");
    for (path, wrong) in [
        ("/version", json!(2.0)),
        ("/cartridge_sha256", json!("7".repeat(64))),
        ("/route/grid", json!("33x24")),
        ("/route/grid", json!("01x24")),
        ("/route/actions/0/name", json!(START)),
        ("/route/actions/0/name", json!("Private!")),
        ("/route/actions/0/kind", json!("wait")),
        ("/route/actions/0/status", json!("pending")),
        ("/route/actions/0/request", json!(false)),
        ("/route/actions/0/ticks", json!(1)),
        ("/route/actions/0/last_request", json!(3)),
        ("/route/actions/0/distance", json!(1u64 << 32)),
        ("/route/actions/1/armed_request", Value::Null),
    ] {
        let mut bad = b.clone();
        *bad.pointer_mut(path).unwrap() = wrong;
        assert!(compare(&a, &bad, opts).is_err(), "{path}");
    }
    b["route"]["actions"].as_array_mut().unwrap().reverse();
    assert!(compare(&a, &b, opts).is_err());
}

#[test]
fn a_wider_view_changes_the_launch_even_when_the_actions_match() {
    let a = report();
    let mut b = a.clone();
    b["wider_view"] = json!(true);
    let result = judged(&a, &b, Default::default());
    assert_eq!(result["verdict"], "pass");
    assert_eq!(result["setup_differences"], json!(["wider_view"]));
    assert_eq!(
        judged(&b, &b, Default::default())["setup_differences"],
        json!([])
    );
    for bad in [json!(false), json!(1), Value::Null] {
        b["wider_view"] = bad;
        assert!(compare(&b, &b, Default::default()).is_err());
        assert!(audio::compare(&b, &b, START, 0, 2).is_err());
        assert!(frames::measure(&b, START, END).is_err());
        assert!(thread::measure(&b, LOG, START, 0, 2).is_err());
    }
}

#[test]
fn audio_needs_matching_views_even_with_identical_samples() {
    let a = report();
    let mut b = a.clone();
    b["wider_view"] = json!(true);
    assert!(audio::compare(&a, &a, START, 0, 2).is_ok());
    assert!(audio::compare(&b, &b, START, 0, 2).is_ok());
    assert!(audio::compare(&a, &b, START, 0, 2).is_err());
}

#[test]
fn a_save_proof_cannot_switch_view_in_any_of_the_five_runs() {
    let mut all = saves();
    for report in &mut all {
        report["wider_view"] = json!(true);
    }
    assert_eq!(check(all.clone(), None).unwrap()["verdict"], "pass");
    for role in 0..5 {
        let mut mixed = all.clone();
        mixed[role].as_object_mut().unwrap().remove("wider_view");
        assert!(check(mixed, None).is_err(), "{role}");
    }
}

fn timed(mut run: Value, switch: Option<(usize, u64)>, reset: bool) -> Value {
    let exact = json!({"name":"exact","version":1,"costs":{}});
    let fast = json!({"name":"fast","version":8,"costs":{
        "slice_ticks":3072,"idle_slice_ticks":24576,"burst_instruction_ticks":1,"line_fill_ticks":44,"rsp_half_ticks":3}});
    let mut history = vec![json!({"event":"boot","request":0,"ticks":0,"profile":exact})];
    if reset {
        run["snap_station"] = json!({"resets_before":[1]});
        history.push(json!({"event":"reset","request":1,"ticks":0,"profile":exact}));
        run["fields"][0]["ticks"] = json!(300);
    }
    if let Some((at, ticks)) = switch {
        history.push(json!({"event":"switch","request":at,"ticks":ticks,"profile":fast}));
        run["engine"] = json!("fast");
        run["timing_contract"] = json!("mixed");
    }
    run["timing"] = json!({"schema":1,"requested":fast,"effective":history});
    if run.get("route").is_some() {
        run["route"]["timing"] = run["timing"].clone();
    }
    run
}

#[test]
fn only_consistent_per_boot_timing_supports_comparison() {
    let a = timed(report(), None, false);
    let b = timed(report(), Some((1, 99)), true);
    assert_eq!(judged(&a, &b, Default::default())["timing"], "different");
    assert_eq!(
        judged(&a, &b, Default::default())["timing_requests_differ"],
        false
    );
    assert_eq!(
        judged(&a, &report(), Default::default())["timing"],
        "unknown"
    );
    assert_eq!(judged(&b, &b, Default::default())["timing"], "same");
    let mut earlier = b.clone();
    let mut profile = earlier["timing"]["requested"].clone();
    profile["version"] = json!(7);
    let costs = profile["costs"].as_object_mut().unwrap();
    costs.remove("idle_slice_ticks");
    earlier["timing"]["effective"][2]["profile"] = profile.clone();
    earlier["timing"]["requested"] = profile;
    earlier["route"]["timing"] = earlier["timing"].clone();
    let changed = judged(&earlier, &b, Default::default());
    assert_eq!(changed["timing"], "different");
    assert_eq!(changed["timing_requests_differ"], true);
    for (path, value) in [
        ("/fields/2/index", json!(4)),
        ("/fields/1/ticks", json!(201)),
        ("/snap_station/resets_before", json!([])),
        ("/timing/schema", json!(true)),
        ("/timing/requested/version", json!(9)),
        ("/timing/requested/version", json!(3)),
        ("/timing/effective/2/profile/name", json!("exact")),
        ("/timing/effective/2/ticks", json!(201)),
        ("/timing/effective/1/ticks", json!(1)),
        ("/engine", json!("exact")),
        ("/timing_contract", json!("exact")),
    ] {
        let mut bad = b.clone();
        *bad.pointer_mut(path).unwrap() = value;
        bad["route"]["timing"] = bad["timing"].clone();
        assert!(compare(&a, &bad, Default::default()).is_err(), "{path}");
    }
    let bad = timed(report(), Some((1, 99)), false);
    assert!(compare(&a, &bad, Default::default()).is_err());
}

#[test]
fn require_each_request_and_scanout_for_completed_spans() {
    let mut a = report();
    a["render_scale"] = json!(1);
    for (path, value) in [
        ("/requested_fields", json!(1)),
        ("/requested_fields", json!(12.0)),
        ("/halt", json!({})),
        ("/fields/4/index", json!(0)),
        ("/fields/3/ticks", json!(300)),
        ("/fields/2/outcome", json!("no_field")),
        ("/fields/2/scanout/height", json!(0)),
        ("/fields/1/scanout/capture_stage", json!("screenshot")),
        ("/fields/1/scanout/rgb_sha256", json!("A".repeat(64))),
        ("/route/actions/1/armed_request", json!(1)),
        ("/route/actions/0/last_request", json!(7)),
        ("/renderer", json!("")),
        ("/expansion_pak", json!(1)),
        ("/render_scale", json!(3)),
    ] {
        let mut bad = a.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(audio::compare(&a, &bad, START, 0, 2).is_err(), "{path}");
        assert!(thread::measure(&bad, LOG, START, 0, 2).is_err(), "{path}");
        assert!(frames::measure(&bad, START, END).is_err(), "{path}");
    }
    for (start, skip, fields) in [
        ("absent", 0, 2),
        (START, 0, 0),
        (START, u32::MAX, 2),
        (START, 0, u32::MAX),
    ] {
        assert!(audio::compare(&a, &a, start, skip, fields).is_err());
        assert!(thread::measure(&a, LOG, start, skip, fields).is_err());
    }
}

#[test]
fn validate_all_audio_but_measure_only_the_play_span_inclusive_of_both_percent_edges() {
    let a = report();
    let mut b = a.clone();
    b["fields"][0]["audio"]["incomplete"] = json!(true);
    b["audio"]["incomplete"] = json!(true);
    b["engine"] = json!("fast");
    for (n, pass) in [(989, false), (990, true), (1010, true), (1011, false)] {
        b["fields"][3]["audio"]["frames"] = json!(n - 400);
        b["fields"][3]["audio"]["segments"][0]["frames"] = json!(n - 400);
        b["audio"]["frames"] = json!(n + 150);
        let counts = audio::compare(&a, &b, START, 0, 2).unwrap();
        assert_eq!(counts["reference_frames"], 1000);
        assert_eq!(counts["difference"], n - 1000);
        assert_eq!(counts["verdict"] == "pass", pass);
        assert!(audio::compare(&b, &a, START, 0, 2).is_err());
    }
    assert_eq!(
        audio::compare(&a, &b, START, 1, 2).unwrap()["reference_frames"],
        680
    );
    assert!(audio::compare(&a, &b, START, 3, 1).is_err());
    for (path, value) in [
        ("/fields/2/audio/incomplete", json!(true)),
        ("/fields/4/audio/segments/0/clock_hz", json!(2)),
        ("/audio/incomplete", json!(false)),
        ("/audio/frames", json!(1)),
        ("/route/actions/0/last_request", json!(4)),
        ("/renderer", json!("other")),
    ] {
        let mut bad = b.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(audio::compare(&a, &bad, START, 0, 2).is_err(), "{path}");
    }
}

#[test]
fn thread_and_monotonic_clocks_remain_distinct_and_all_samples_must_agree() {
    let a = report();
    let counts = thread::measure(&a, LOG, START, 0, 2).unwrap();
    assert_eq!(counts["thread_cpu_ns"], 31);
    assert_eq!(counts["monotonic_ns"], 90);
    assert_eq!(counts["thread_cpu_ns_per_field"], 16);
    assert_eq!(
        thread::measure(&a, LOG, START, 1, 2).unwrap()["thread_cpu_ns"],
        56
    );
    let log = String::from_utf8_lossy(LOG);
    let high = log.replace("1916", &i64::MAX.to_string());
    let large = thread::measure(&a, high.as_bytes(), START, 0, 5).unwrap();
    assert_eq!(large["thread_cpu_ns"], i64::MAX - 800);
    assert_eq!(large["cpu_exceeds_monotonic"], true);
    for (old, new) in [
        ("fieldcpu", "bad fieldcpu"),
        ("1916", "1866"),
        ("2460", "2399"),
        ("1916", "01916"),
        ("1916", "+1916"),
        ("1916", "1.916e3"),
        ("1916", "-1"),
        ("8010", "9223372036854775808"),
        ("9 6", "18446744073709551616 6"),
        ("9 6", "9 4"),
        ("1916 2460", "1916  2460"),
        ("8000", "-0"),
    ] {
        let bad = log.replace(old, new);
        assert!(
            thread::measure(&a, bad.as_bytes(), START, 0, 2).is_err(),
            "{old} to {new}"
        );
    }
    for bad in [
        &LOG[..LOG.len() - 1],
        &LOG[..LOG.len() - 50],
        &[LOG, LOG].concat(),
    ] {
        assert!(thread::measure(&a, bad, START, 0, 2).is_err());
    }
}

const SECOND: u64 = 93_750_000;

#[test]
fn count_flips_only_with_a_changed_picture_and_include_the_right_edge_of_each_second() {
    let mut run = report();
    let seed = 200;
    for (i, offset) in [
        (2, 1),
        (3, SECOND),
        (4, 2 * SECOND + 1),
        (5, 2 * SECOND + 2),
        (6, 2 * SECOND + 3),
    ] {
        run["fields"][i]["ticks"] = json!(seed + offset);
    }
    run["route"]["actions"][0]["ticks"] = json!(seed + 2 * SECOND + 1);
    let result = frames::measure(&run, START, END).unwrap();
    assert_eq!(result["fields"], 3);
    assert_eq!(result["flips"], 2);
    assert_eq!(result["frames"], 2);
    assert_eq!(result["tail_frames"], 1);
    assert_eq!(
        result["histogram"],
        json!([{"frames":0,"seconds":1},{"frames":1,"seconds":1}])
    );
    assert!(result["mode"].is_null());
    run["fields"][2]["scanout"]["rgb_sha256"] = json!("a".repeat(64));
    let result = frames::measure(&run, START, END).unwrap();
    assert_eq!(result["in_place_changes"], 1);
    assert_eq!(result["flips"], 2);
    assert_eq!(result["frames"], 1);
    assert_eq!(result["mode"], 0);
    assert!(frames::measure(&run, END, START).is_err());
    // Even near the u64 clock limit memory use is proportional to requests.
    for i in 4..7 {
        run["fields"][i]["ticks"] = json!(u64::MAX - 6 + i as u64);
    }
    run["route"]["actions"][0]["ticks"] = run["fields"][4]["ticks"].clone();
    let result = frames::measure(&run, START, END).unwrap();
    assert_eq!(result["whole_seconds"], (u64::MAX - 2 - seed) / SECOND);
    assert_eq!(result["mode"], 0);
}

fn vi(run: &mut Value, index: usize, reg: usize, n: u32) {
    let field = &mut run["fields"][index]["vi_memory"];
    field["registers"][reg] = json!(format!("0x{n:08X}"));
    if reg == 1 {
        field["physical"] = field["registers"][reg].clone();
    }
}

#[test]
fn vi_requires_a_stable_active_nonoverlapping_progressive_source() {
    let a = report();
    for (reg, n) in [
        (0, 0x3306),
        (0, 0x3342),
        (0, 0x3300),
        (1, 0),
        (1, 0x100001),
        (1, 0x3fff00),
        (2, 0),
        (2, 638),
        (4, 1024),
        (6, 524),
        (9, 0x006b02ec),
        (10, 0x002101ff),
        (10, 0x00250200),
        (12, 0),
        (13, 0x10001000),
    ] {
        let mut bad = a.clone();
        vi(&mut bad, 3, reg, n);
        assert!(frames::measure(&bad, START, END).is_err(), "{reg} {n}");
    }
    let mut close = a.clone();
    vi(&mut close, 4, 1, 0x100002); // The overlapping origins are not adjacent.
    assert!(frames::measure(&close, START, END).is_err());
    for (control, bytes) in [(0x3302, 2), (0x3303, 4)] {
        let mut run = a.clone();
        for i in 1..=4 {
            vi(&mut run, i, 0, control);
            vi(&mut run, i, 3, i as u32);
            vi(&mut run, i, 4, 2 * i as u32);
        }
        let origin = 0x100000 + 640 * 237 * bytes;
        vi(&mut run, 3, 1, origin);
        assert_eq!(frames::measure(&run, START, END).unwrap()["frames"], 2);
        vi(&mut run, 3, 1, origin - bytes);
        assert!(frames::measure(&run, START, END).is_err());
    }
}

#[test]
fn gamma_dither_requires_explicit_noise_suppression() {
    let mut a = report();
    for i in 1..=4 {
        vi(&mut a, i, 0, 0x3306);
    }
    assert!(
        frames::measure(&a, START, END)
            .unwrap_err()
            .to_string()
            .contains("--no-vi-gamma-dither")
    );
    for dither in [json!(true), Value::Null, json!(0)] {
        a["vi_gamma_dither"] = dither;
        assert!(frames::measure(&a, START, END).is_err());
    }
    a["vi_gamma_dither"] = json!(false);
    assert_eq!(
        frames::measure(&a, START, END).unwrap()["vi_gamma_dither"],
        false
    );
}

fn check(runs: [Value; 5], pak: Option<u8>) -> Result<Value> {
    save::compare(runs.into_iter().map(Ok), START, END, RESUME, pak)
}

fn mount(runs: &mut [Value; 5], value: &str) {
    runs[2]["save"]["final_sha256"] = json!(value);
    runs[2]["save"]["changed"] = json!(value != "a".repeat(64));
    runs[4]["save"]["initial_sha256"] = json!(value);
    runs[4]["save"]["changed"] = json!(value != "d".repeat(64));
}

#[test]
fn save_requires_an_earned_write_before_reload_and_an_observed_control_miss() {
    assert_eq!(check(saves(), None).unwrap()["verdict"], "pass");
    for (hash, failure) in [
        ("b".repeat(64), "unchanged"),
        ("a".repeat(64), "same_as_boot"),
        (digest(&[0xff; 512]), "erased"),
    ] {
        let mut runs = saves();
        mount(&mut runs, &hash);
        assert_eq!(check(runs, None).unwrap()["failures"], json!([failure]));
    }
    for (to, from, reason) in [(3, 4, "control_matched"), (4, 3, "reload_missed")] {
        let mut runs = saves();
        runs[to]["route"] = runs[from]["route"].clone();
        assert_eq!(check(runs, None).unwrap()["failures"], json!([reason]));
    }
    let mut runs = saves();
    mount(&mut runs, &digest(&[0; 512]));
    assert_eq!(check(runs, None).unwrap()["verdict"], "pass");
}

#[test]
fn no_intervention_or_replay_difference_can_count_as_progress() {
    let original = saves();
    for role in 0..5 {
        for extra in [
            "state",
            "roundtrip",
            "pak_changes",
            "movie",
            "verify_trace",
            "snap_station",
        ] {
            let mut runs = original.clone();
            runs[role][extra] = Value::Null;
            assert!(check(runs, None).is_err(), "{role} {extra}");
        }
        for (key, bad) in [
            ("busy", json!(1)),
            ("changed", json!(false)),
            ("bytes", json!(513)),
            ("kind", json!("sram")),
            ("initial_sha256", json!("not a digest")),
        ] {
            let mut runs = original.clone();
            runs[role]["save"][key] = bad;
            assert!(check(runs, None).is_err(), "{role} {key}");
        }
    }
    for (role, path, bad) in [
        (0, "/route/script_out/requests", json!(6)),
        (0, "/route/script_out/written", json!(false)),
        (1, "/save_written", json!(false)),
        (2, "/save/busy", json!(true)),
        (2, "/input/script_sha256", json!("0".repeat(64))),
        (1, "/fields/1/scanout/width", json!(640.0)),
        (2, "/fields/2/ticks", json!(301)),
        (2, "/requested_fields", json!(6)),
        (3, "/save/initial_sha256", json!("0".repeat(64))),
        (3, "/fields/1/outcome", json!("no_field")),
        (4, "/input_sha256", json!("7".repeat(64))),
        (4, "/timing_contract", json!("fast")),
        (4, "/route/actions/0/armed_request", json!(1)),
    ] {
        let mut runs = original.clone();
        *runs[role].pointer_mut(path).unwrap() = bad;
        assert!(check(runs, None).is_err(), "{role} {path}");
    }
    for extra in [
        "host",
        "execution",
        "rsp_blocks",
        "renderer_profile",
        "voice_unit",
    ] {
        let mut runs = original.clone();
        runs[1][extra] = json!({"port":2,"said":[],"engine":"other","enabled":true});
        assert!(check(runs, None).is_err(), "{extra}");
    }
    let mut wrong = original;
    wrong.swap(1, 2);
    assert!(check(wrong, None).is_err());
}

#[test]
fn compare_timing_only_through_the_selected_prefix_and_verify_final_state_on_full_replay() {
    let [play, before, after, control, reload] = saves();
    let switch = Some((3, 370));
    let mut runs = [
        timed(play, switch, false),
        timed(before, None, false),
        timed(after, switch, false),
        timed(control, None, false),
        timed(reload, None, false),
    ];
    assert_eq!(check(runs.clone(), None).unwrap()["timing"], "different");
    runs[2]["timing"]["effective"][1]["ticks"] = json!(371);
    assert!(check(runs, None).is_err());

    let mut full = saves();
    full[0]["fields"].as_array_mut().unwrap().truncate(5);
    full[0]["route"]["actions"][0]["last_request"] = json!(4);
    full[0]["route"]["script_out"]["requests"] = json!(5);
    assert!(check(full.clone(), None).is_err()); // Final save differs.
    full[0]["save"] = full[2]["save"].clone();
    assert_eq!(check(full.clone(), None).unwrap()["verdict"], "pass");
    full[2]["state_digest"] = json!("7".repeat(64));
    assert!(check(full, None).is_err());
}

#[test]
fn refuse_a_best_distance_or_hold_contradicted_by_known_pictures() {
    let mut runs = saves();
    let mark = &mut runs[3]["route"]["actions"][0];
    mark["best"]["distance"] = json!(0);
    // This control's best is now as close as the matched picture. Two
    // identical consecutive best pictures contradict the reported miss.
    assert!(check(runs, None).is_err());
    for (role, index, hash) in [(3, 2, "b"), (3, 1, "c"), (4, 0, "b"), (4, 1, "b")] {
        let mut runs = saves();
        runs[role]["fields"][index]["scanout"]["rgb_sha256"] = json!(hash.repeat(64));
        assert!(check(runs, None).is_err(), "{role} {index}");
    }
    for (role, field, bad) in [
        (3, "request", 4),
        (4, "distance", 1),
        (4, "request", 3),
        (3, "distance", 25501),
    ] {
        let mut runs = saves();
        runs[role]["route"]["actions"][0]["best"][field] = json!(bad);
        assert!(check(runs, None).is_err());
    }
}

fn cards(port: usize, board: bool) -> [Value; 5] {
    let mut runs = saves();
    for (i, run) in runs.iter_mut().enumerate() {
        let mut pak = run["save"].clone();
        pak["kind"] = json!("controller");
        pak["written"] = json!(matches!(i, 1 | 2));
        run["paks"] = json!([null, null, null, null]);
        run["paks"][port - 1] = pak;
        if board {
            run["save"]["initial_sha256"] = json!("a".repeat(64));
        } else {
            run["save"] = Value::Null;
        }
    }
    runs
}

#[test]
fn carry_only_the_chosen_controller_pak_and_hold_other_storage_constant() {
    for port in 1..=4 {
        for board in [true, false] {
            let runs = cards(port, board);
            assert_eq!(
                check(runs.clone(), Some(port as u8)).unwrap()["verdict"],
                "pass"
            );
            assert!(check(runs, Some((port % 4 + 1) as u8)).is_err());
        }
    }
    for port in [None, Some(0), Some(5)] {
        assert!(check(cards(1, false), port).is_err());
    }
    for role in 0..5 {
        for (key, bad) in [
            ("kind", json!("rumble")),
            ("written", json!(0)),
            ("changed", json!(false)),
            ("initial_sha256", json!("0".repeat(64))),
        ] {
            let mut runs = cards(1, true);
            runs[role]["paks"][0][key] = bad;
            assert!(check(runs, Some(1)).is_err(), "{role} {key}");
        }
        let mut runs = cards(1, true);
        runs[role]["save"]["initial_sha256"] = json!("7".repeat(64));
        assert!(check(runs, Some(1)).is_err());
        let mut runs = cards(1, false);
        runs[role]["paks"][1] = runs[role]["paks"][0].clone();
        assert!(check(runs, Some(1)).is_err());
    }
    let mut runs = cards(1, false);
    runs[2]["paks"][0]["written"] = json!(false);
    assert!(check(runs, Some(1)).is_err());
    for fill in [0, 0xff] {
        let mut runs = cards(1, false);
        let empty = json!(digest(&[fill; 32768]));
        runs[2]["paks"][0]["final_sha256"] = empty.clone();
        runs[4]["paks"][0]["initial_sha256"] = empty;
        assert_eq!(check(runs, Some(1)).unwrap()["failures"], json!(["erased"]));
    }
}
