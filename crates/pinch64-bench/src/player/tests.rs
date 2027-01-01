// SPDX-License-Identifier: GPL-3.0-or-later

//! Hand-authored observations from the published Qt and current Slint
//! formats. No private reports or player implementation enter these tests.

use super::*;
use interval::{Clock, measure};

const QPC: [i64; 5] = [10_000_000, 1000, 1010, 20_001_010, 20_001_020];

fn report() -> Value {
    parse_json(include_bytes!("report.json")).unwrap()
}

#[test]
fn manual_save_board_is_a_valid_slint_observation() {
    let mut value = slint(report());
    value["session"]["save_board"]["source"] = json!("manual");
    assert!(observation::Observation::read(&value).is_ok());
    value["session"]["save_board"]["source"] = json!("unknown");
    assert!(observation::Observation::read(&value).is_err());
}

fn remove(v: &mut Value, key: &str) {
    v.as_object_mut().unwrap().remove(key).unwrap();
}

fn slint(mut value: Value) -> Value {
    value["scope"] = json!("pinch64-slint-player");
    remove(&mut value["build"], "qt_runtime");
    value["build"]["slint_version"] = json!("1.19.1");
    let backend = &mut value["backend"];
    remove(backend, "qt_graphics");
    backend["window_system"] = json!("win32");
    backend["slint_backend"] = json!("winit");
    backend["slint_renderer"] = json!("femtovg-wgpu");
    backend["slint_graphics"] = json!("dx12");
    let session = &mut value["session"];
    session["cpu_engine"] = json!("reference");
    session["rsp_engine"] = json!("native");
    session["picture_quality"] =
        json!({"mode":"fixed","scale":1,"reason":"only_qualified_setting"});
    session["wider_view"] = json!(false);
    if session["audio_callback"]["trimmed_frames"].is_null() {
        session["audio_callback"]["trimmed_frames"] = json!(0);
    }
    if session["worker_pacing"]["guest_ticks"].is_null() {
        session["worker_pacing"]["guest_ticks"] = json!(375_000_000);
    }
    value
}

fn profiled(v: Value, version: u32) -> Value {
    let mut v = slint(v);
    let session = &mut v["session"];
    let fast = json!({"name":"fast","version":version,"costs":{"slice_ticks":3072,
        "burst_instruction_ticks":1,"line_fill_ticks":44,"rsp_half_ticks":3}});
    session["timing_contract"] = json!("fast");
    session["timing_reason"] = json!("default");
    session["cpu_engine"] = json!("native");
    session["timing"] = json!({"requested":fast,"running":fast,"last_restore":null});
    v
}

fn markers(ticks: u64) -> [Value; 2] {
    let mut a = report();
    remove(&mut a["session"], "input_sha256");
    a["session"]["worker_pacing"]["guest_ticks"] = json!(375_000_000);
    a["session"]["audio_callback"]["trimmed_frames"] = json!(10);
    let mut b = a.clone();
    remove(&mut a["session"], "worker_window");
    let s = &mut b["session"];
    s["worker_pacing"] = json!({"guest_ticks":375_000_000+ticks,"requests":360,
        "work_ns":4_300_000_000_u64,"elapsed_wait_ns":1_670_000_000,"requested_wait_ns":1_700_000_000,
        "late_requests":12,"rebases":2,"max_late_ns":80_000_000});
    s["worker_run"] = json!({"requests":120,"late_requests":5,"late_bursts":2,"longest_late_burst":4,
        "consecutive_late":1,"max_work_ns":60_000_000,"max_work_request":244,
        "max_late_ns":70_000_000,"max_late_request":245,
        "work_over_period":4,"work_over_two_periods":2,"work_over_four_periods":0});
    s["audio_producer"]["batches"] = json!(420);
    s["audio_producer"]["dropped_frames"] = json!(12);
    s["audio_producer"]["recovery_silence_frames"] = json!(4800);
    s["audio_callback"]["requests"] = json!(590);
    s["audio_callback"]["short_pulls"] = json!(4);
    s["audio_callback"]["low_after_pull"] = json!(8);
    s["audio_callback"]["missing_frames"] = json!(200);
    s["audio_callback"]["trimmed_frames"] = json!(13);
    [a, b]
}

fn timed(ticks: u64) -> [Value; 2] {
    let mut reports = markers(ticks).map(slint);
    for v in &mut reports {
        let p = &mut v["session"]["worker_pacing"];
        p["timeline"] = json!(2);
        p["slow_requests"] = json!(1);
        p["uncapped_requests"] = json!(3);
    }
    let run = &mut reports[1]["session"]["worker_run"];
    run["guest_ticks"] = json!(ticks);
    run["rebased_late_ns"] = json!(60_000_000);
    run["remaining_late_ns"] = json!(10_000_000);
    reports
}

fn interval([a, b]: &[Value; 2]) -> Result<Value> {
    measure(a, b, Clock::new(QPC)?)
}
fn pair(a: &Value, b: &Value) -> Result<Value> {
    compare([Ok(a.clone()), Ok(b.clone())].into_iter())
}

#[test]
fn private_match_keys_are_excluded_and_signed_costs_retain_shortages() -> Result<()> {
    let mut b = report();
    b["build"]["executable_sha256"] = json!("b".repeat(64));
    let s = &mut b["session"];
    s["private"] = json!("private");
    s["worker_pacing"]["work_ns"] = json!(3_000_000_000_u64);
    s["worker_pacing"]["late_requests"] = json!(3);
    s["audio_callback"]["short_pulls"] = json!(1);
    s["audio_callback"]["missing_frames"] = json!(50);
    s["audio_callback"]["requests"] = json!(387);
    s["audio_producer"]["batches"] = json!(298);
    s["audio_producer"]["unavailable_batches"] = json!(2);
    s["audio_producer"]["dropped_frames"] = json!(45);
    let result = compare([report(), b, report()].into_iter().map(Ok))?;
    assert_eq!(result["requests"], 240);
    assert_eq!(result["guest_audio_batches"], 300);
    let second = &result["samples"][1];
    assert_eq!(second["executable_sha256"], "b".repeat(64));
    assert_eq!(second["counters"]["recovery_silence_frames"], 2400);
    for (key, expected) in [
        ("work_ns", -100_000_000),
        ("late_requests", -4),
        ("callback_requests", -3),
        ("missing_frames", -80),
        ("recovery_silence_frames", 0),
        ("unavailable_batches", 2),
        ("dropped_frames", 45),
    ] {
        assert_eq!(second["delta_from_first"][key], expected);
    }
    assert!(
        result["samples"][2]["delta_from_first"]
            .as_object()
            .unwrap()
            .values()
            .all(|v| v == 0)
    );
    let printed = result.to_string();
    assert!(!printed.contains("private") && !printed.contains(&"f".repeat(64)));
    Ok(())
}

#[test]
fn trim_is_optional_only_across_different_older_executables() -> Result<()> {
    let mut a = report();
    a["session"]["audio_callback"]["trimmed_frames"] = json!(6688);
    assert!(pair(&report(), &a).is_err());
    a["build"]["executable_sha256"] = json!("b".repeat(64));
    let result = pair(&report(), &a)?;
    assert!(
        result["samples"][1]["delta_from_first"]
            .get("trimmed_frames")
            .is_none()
    );
    let mut b = a.clone();
    b["session"]["audio_callback"]["trimmed_frames"] = json!(0);
    b["session"]["audio_producer"]["dropped_frames"] = json!(2400);
    let result = pair(&a, &b)?;
    assert_eq!(
        result["samples"][1]["delta_from_first"]["trimmed_frames"],
        -6688
    );
    assert_eq!(
        result["samples"][1]["delta_from_first"]["dropped_frames"],
        2400
    );
    b["session"]["audio_callback"]["trimmed_frames"] = json!(false);
    assert!(pair(&b, &b).is_err());
    Ok(())
}

#[test]
fn frontend_build_backend_controller_and_memory_identity_are_separate_evidence() -> Result<()> {
    let original = slint(report());
    assert!(pair(&original, &report()).is_err() && pair(&report(), &original).is_err());
    assert!(paused(&original, &"a".repeat(64)).is_ok());
    assert!(paused(&original, &"b".repeat(64)).is_err());
    for (pointer, value) in [
        ("/backend/guest_vulkan/driver_version", json!(5)),
        ("/session/active_memory_mib", json!(4)),
        ("/build/architecture", json!("arm64")),
        ("/session/rsp_engine", json!("reference")),
        ("/session/phase", json!("Playing")),
        ("/session/active_paks/2", json!("Pak")),
        ("/session/picture_quality/scale", json!(2)),
        ("/session/wider_view", json!(true)),
        ("/session/worker_pacing/guest_ticks", json!(1)),
        ("/session/eeprom_activity/writes_busy", json!(0)),
        ("/session/input_sha256", json!("a".repeat(64))),
    ] {
        let mut altered = original.clone();
        *altered.pointer_mut(pointer).unwrap() = value;
        pair(&altered, &altered)?;
        assert!(pair(&original, &altered).is_err(), "{pointer}");
    }
    for (pointer, value) in [
        ("/schema", json!(true)),
        ("/build/executable_sha256", Value::Null),
        ("/build/slint_version", json!("unavailable")),
        ("/backend/slint_graphics", json!("software")),
        ("/backend/guest_vulkan/api_version", json!(0)),
        ("/backend/window_system", json!("unavailable")),
        ("/session/controller_modes", json!(["Auto"])),
        ("/session/cpu_engine", json!("other")),
        ("/session/expansion_conflict", json!(0)),
        ("/session/picture_quality/scale", json!(1.0)),
        ("/session/wider_view", json!("on")),
        ("/session/worker_pacing/late_requests", json!(241)),
        ("/session/worker_pacing/rebases", json!(true)),
        ("/session/audio_producer/recovery_silence_frames", json!(-1)),
        ("/session/audio_callback/short_pulls", json!(6)),
        ("/session/audio_callback/missing_frames", json!(0)),
        ("/session/audio_callback/requests", json!(0)),
        ("/session/temporary_state", json!("Loaded")),
        ("/session/save_blocked", json!(true)),
        ("/session/phase", json!("Home")),
    ] {
        let mut v = original.clone();
        *v.pointer_mut(pointer).unwrap() = value;
        assert!(pair(&v, &v).is_err(), "{pointer}");
    }
    for key in [
        "worker_window",
        "input_sha256",
        "worker_pacing",
        "audio_callback",
        "requested_memory_mib",
    ] {
        let mut v = original.clone();
        remove(&mut v["session"], key);
        assert!(pair(&v, &v).is_err(), "{key}");
    }
    Ok(())
}

#[test]
fn timing_requires_one_version_and_a_consistent_restore_history() -> Result<()> {
    let mut older = slint(report());
    let p = profiled(report(), 1);
    let previous = profiled(report(), 2);
    let dma = profiled(report(), 3);
    let cache = profiled(report(), 4);
    let mi = profiled(report(), 5);
    let gate = profiled(report(), 6);
    let v = profiled(report(), 7);
    assert!(pair(&gate, &gate).is_ok());
    assert!(pair(&gate, &v).is_err());
    assert!(pair(&mi, &mi).is_ok());
    assert!(pair(&mi, &v).is_err());
    assert!(pair(&cache, &cache).is_ok());
    assert!(pair(&cache, &v).is_err());
    assert!(pair(&dma, &dma).is_ok());
    assert!(pair(&dma, &v).is_err());
    assert!(pair(&previous, &dma).is_err());
    assert!(pair(&previous, &previous).is_ok());
    assert!(pair(&previous, &v).is_err());
    assert!(pair(&previous, &p).is_err());
    assert_eq!(pair(&v, &v)?["timing"], v["session"]["timing"]);
    assert!(pair(&older, &p).is_err() && pair(&p, &older).is_err() && pair(&v, &p).is_err());
    assert_eq!(pair(&older, &older)?["timing"], Value::Null);
    let mut room = v.clone();
    room["session"]["room"] = json!(true);
    assert!(pair(&room, &room).is_ok());
    assert!(pair(&room, &v).is_err() && pair(&v, &room).is_err());
    room["session"]["room"] = json!("true");
    assert!(pair(&room, &room).is_err());
    let mut values = markers(187_500_000).map(|v| profiled(v, 1));
    let exact = json!({"name":"exact","version":1,"costs":{}});
    // A room before the field existed.
    let mut alone = v.clone();
    alone["session"]["timing_contract"] = json!("exact");
    alone["session"]["timing_reason"] = json!("default");
    alone["session"]["timing"] = json!({"requested":exact,"running":exact,"last_restore":null});
    room = alone.clone();
    room["session"]["timing_reason"] = json!("room");
    assert!(pair(&room, &room).is_ok() && pair(&alone, &alone).is_ok());
    assert!(pair(&room, &alone).is_err() && pair(&alone, &room).is_err());
    let restored = json!({"profile":exact,"matches_request":false});
    for report in &mut values {
        report["session"]["timing"]["last_restore"] = restored.clone();
    }
    interval(&values)?;
    values[0]["session"]["timing"]["last_restore"] = Value::Null;
    assert!(interval(&values).is_err());
    older = p.clone();
    older["session"]["timing"]["last_restore"] = restored.clone();
    assert!(pair(&older, &older).is_err());
    for (path, value) in [
        (
            "/timing/last_restore",
            json!({"profile":exact,"matches_request":true}),
        ),
        ("/timing/requested/version", json!(2)),
        ("/timing/running/costs/slice_ticks", json!(3073)),
        ("/timing_reason", json!("not_switched")),
        ("/timing_reason", json!("room")),
        (
            "/timing/last_restore",
            json!({"profile":v["session"]["timing"]["requested"],"matches_request":false}),
        ),
    ] {
        let mut sample = p.clone();
        *sample["session"].pointer_mut(path).unwrap() = value;
        assert!(pair(&sample, &sample).is_err(), "{path}");
    }
    Ok(())
}

#[test]
fn both_wall_brackets_and_only_current_peaks_count() -> Result<()> {
    let mut reports = markers(187_500_000);
    let summary = interval(&reports)?;
    assert_eq!(summary["guest_ticks"], 187_500_000);
    assert_eq!(summary["elapsed_seconds"], json!([1.9999998, 2.0000022]));
    assert_eq!(
        summary["pace"],
        json!([20_000_000.0 / 20_000_022.0, 20_000_000.0 / 19_999_998.0])
    );
    assert_eq!(summary["relative_to_1x"], "unresolved");
    let w = &summary["worker"];
    assert_eq!(w["max_late_ns"], 70_000_000);
    assert_eq!(w["work_ns"], 1_200_000_000);
    assert_eq!(w["late_bursts"], 2);
    assert_eq!(w["rebases"], 1);
    assert_eq!(summary["audio"]["missing_frames"], 70);
    assert_eq!(summary["audio"]["trimmed_frames"], 3);
    assert_eq!(summary["audio"]["dropped_frames"], 12);
    assert!(!summary.to_string().contains(&"a".repeat(64)));
    for r in &mut reports {
        r["session"]["eeprom_activity"]["buffered"] = json!(true);
    }
    let s = &mut reports[1]["session"];
    s["eeprom_activity"]["writes_accepted"] = json!(2);
    s["worker_pacing"]["late_requests"] = json!(7);
    s["worker_pacing"]["rebases"] = json!(1);
    for key in [
        "late_requests",
        "late_bursts",
        "longest_late_burst",
        "consecutive_late",
        "max_late_ns",
        "max_late_request",
    ] {
        s["worker_run"][key] = json!(0);
    }
    s["worker_run"]["private"] = json!("private");
    s["audio_callback"]["private"] = json!("private");
    s["audio_callback"]["low_at_step_start"] = json!(122);
    let current = interval(&reports)?;
    assert_eq!(current["worker"]["max_late_ns"], 0);
    assert_eq!(current["audio"]["low_at_step_start"], 120);
    assert!(!current.to_string().contains("private"));
    Ok(())
}

#[test]
fn integer_decisions_survive_rounding_of_display_ratios() -> Result<()> {
    let edge = 1i64 << 54;
    for (ticks, outcome) in [
        (edge - 1, "below"),
        (edge, "unresolved"),
        (edge + 4, "unresolved"),
        (edge + 5, "above"),
    ] {
        let [a, b] = markers(ticks as u64);
        let r = measure(&a, &b, Clock::new([93_750_000, 0, 0, edge + 2, edge + 2])?)?;
        assert_eq!(r["relative_to_1x"], outcome);
        if ticks == edge {
            assert_eq!(r["pace"][0], 0.9999999999999998);
        }
    }
    for qpc in [
        [0, 1, 2, 10, 11],
        [10, 2, 1, 40, 41],
        [10, 1, 2, 4, 5],
        [10, 0, 1, 33, 32],
        [10, -1, 1, 33, 34],
    ] {
        assert!(Clock::new(qpc).is_err());
    }
    let [a, b] = markers(187_500_000);
    assert!(measure(&a, &b, Clock::new([10, 1, 2, 11, 12])?).is_err());
    Ok(())
}

#[test]
fn partial_or_inconsistent_session_evidence_cannot_certify_an_interval() {
    for (path, value) in [
        ("/phase", json!("Playing")),
        ("/active_memory_mib", json!(4)),
        ("/worker_pacing/requests", json!(359)),
        ("/worker_pacing/guest_ticks", json!(375_000_000)),
        ("/worker_run/requests", json!(119)),
        ("/worker_pacing/guest_ticks", json!(375_000_119)),
        ("/worker_run/max_late_request", json!(240)),
        ("/worker_run/max_work_request", json!(361)),
        ("/worker_run/max_late_request", json!(359)),
        ("/worker_run/late_bursts", json!(0)),
        ("/worker_run/consecutive_late", json!(6)),
        ("/worker_run/consecutive_late", json!(2)),
        ("/worker_run/max_work_ns", json!(1)),
        ("/worker_run/work_over_period", json!(1)),
        ("/worker_run/late_requests", json!(6)),
        ("/worker_run/max_work_ns", json!(true)),
        ("/worker_pacing/rebases", json!(0)),
        ("/audio_producer/batches", json!(300)),
        ("/audio_callback/requests", json!(390)),
        ("/audio_callback/trimmed_frames", json!(9)),
        ("/audio_callback/missing_frames", json!(130)),
        ("/audio_callback/failed_writes", json!(1)),
        ("/audio_callback/failed_write_frames", json!(1)),
        ("/audio_producer/dry_restarts", json!(123)),
        ("/audio_producer/recovery_silence_frames", json!(9100)),
        ("/audio_callback/low_at_step_start", json!(123)),
        ("/eeprom_activity/writes_accepted", json!(0)),
        ("/eeprom_activity/writes_busy", json!(1)),
        ("/eeprom_activity/reads_busy", json!(2)),
        ("/worker_pacing/max_late_ns", json!(u64::MAX)),
        ("/worker_run/late_bursts", json!(i64::MAX)),
    ] {
        let mut pair = markers(187_500_000);
        *pair[1]["session"].pointer_mut(path).unwrap() = value;
        assert!(interval(&pair).is_err(), "{path}");
    }
    for value in [Value::Null, json!(true)] {
        let mut pair = markers(187_500_000);
        pair[1]["session"]["eeprom_activity"]["buffered"] = value;
        assert!(interval(&pair).is_err());
    }
}

#[test]
fn interrupted_timeline_and_unpaced_requests_do_not_match() -> Result<()> {
    for key in ["uncapped_requests", "slow_requests", "timeline"] {
        let mut v = timed(172_500_000);
        let known = interval(&v)?;
        v[1]["session"]["worker_pacing"][key] = json!(4);
        assert!(interval(&v).is_err());
        remove(&mut v[1]["session"]["worker_pacing"], key);
        assert!(interval(&v).is_err());
        remove(&mut v[0]["session"]["worker_pacing"], key);
        assert_eq!(interval(&v)?, known);
    }
    let mut pair = timed(172_500_000);
    let checked = interval(&pair)?;
    assert_eq!(checked["relative_to_1x"], "below");
    for key in ["guest_ticks", "rebased_late_ns", "remaining_late_ns"] {
        let mut bad = pair.clone();
        remove(&mut bad[1]["session"]["worker_run"], key);
        assert!(interval(&bad).is_err());
    }
    pair[0]["session"]["worker_run"] = json!({});
    assert!(interval(&pair).is_err());
    pair[0]["session"]["worker_run"] = pair[1]["session"]["worker_run"].clone();
    interval(&pair)?;
    pair[1]["session"]["worker_pacing"]["guest_ticks"] = json!(549_062_500);
    assert!(interval(&pair).is_err());
    Ok(())
}

#[test]
fn account_for_each_rebase_the_first_peak_and_the_final_unpaid_lag() -> Result<()> {
    let mut pair = timed(172_500_000);
    for (key, wrong) in [
        ("remaining_late_ns", 70_000_001),
        ("consecutive_late", 0),
        ("rebased_late_ns", 0),
        ("rebased_late_ns", 70_000_001),
        ("max_late_request", 360),
    ] {
        let mut bad = pair.clone();
        bad[1]["session"]["worker_run"][key] = json!(wrong);
        assert!(interval(&bad).is_err(), "{key}");
    }
    assert!(interval(&timed(187_500_000)).is_err());
    pair[1]["session"]["worker_run"]["remaining_late_ns"] = json!(0);
    interval(&pair)?;
    // A final reset adds 60ms just once to 1.84 seconds. Twelve fewer
    // guest ticks exceed even one nanosecond of rounding per request.
    let mut short = timed(172_500_000 - 12);
    short[1]["session"]["worker_run"]["remaining_late_ns"] = json!(0);
    assert!(interval(&short).is_err());
    pair[1]["session"]["worker_pacing"]["rebases"] = json!(6);
    for lag in [70_000_000, 70_000_707, 70_000_708] {
        pair[1]["session"]["worker_run"]["rebased_late_ns"] = json!(lag);
        assert_eq!(interval(&pair).is_ok(), lag == 70_000_708);
    }
    for reset in [false, true] {
        let mut pair = timed(172_500_000);
        let total = if reset { 140_000_000 } else { 70_000_000 };
        pair[1]["session"]["worker_pacing"]["rebases"] = json!(2 + u64::from(reset));
        pair[1]["session"]["worker_run"]["remaining_late_ns"] =
            json!(if reset { 0 } else { 70_000_000 });
        pair[1]["session"]["worker_run"]["rebased_late_ns"] = json!(total);
        interval(&pair)?;
        pair[1]["session"]["worker_run"]["max_late_request"] = json!(360);
        assert!(interval(&pair).is_err());
        pair[1]["session"]["worker_run"]["rebased_late_ns"] = json!(total - 1);
        interval(&pair)?;
    }
    Ok(())
}

fn repeated(n: u64, lag: u64, reset: bool, period: u64) -> Result<([Value; 2], Clock)> {
    let mut pair = timed(n * period * 3 / 32);
    let cost = period + lag;
    let p = &mut pair[1]["session"]["worker_pacing"];
    p["requests"] = json!(240 + n);
    p["late_requests"] = json!(7 + n);
    p["max_late_ns"] = json!(80_000_000.max(lag));
    p["rebases"] = json!(1 + if reset { n } else { 0 });
    p["work_ns"] = json!(3_100_000_000_u64 + n * cost);
    p["requested_wait_ns"] = json!(950_000_000);
    p["elapsed_wait_ns"] = json!(970_000_000);
    let r = &mut pair[1]["session"]["worker_run"];
    for (key, value) in [
        ("requests", n),
        ("late_requests", n),
        ("late_bursts", 1),
        ("longest_late_burst", n),
        ("consecutive_late", n),
        ("max_work_request", 241),
        ("max_work_ns", cost),
        ("max_late_request", 241),
        ("max_late_ns", lag),
        ("work_over_period", n),
        ("work_over_two_periods", n * u64::from(cost > 2 * period)),
        ("work_over_four_periods", n * u64::from(cost > 4 * period)),
        ("rebased_late_ns", if reset { n * lag } else { 0 }),
        ("remaining_late_ns", if reset { 0 } else { lag }),
    ] {
        r[key] = json!(value);
    }
    let finish = (n * cost) as i64;
    Ok((
        pair,
        Clock::new([1_000_000_000, 0, 1, finish + 2, finish + 4])?,
    ))
}

#[test]
fn catch_up_depends_on_periods_and_the_absolute_cap() -> Result<()> {
    for lag in [160_000_000, 160_000_001] {
        for reset in [false, true] {
            let ([a, b], clock) = repeated(1, lag, reset, 10_000_000)?;
            assert_eq!(measure(&a, &b, clock).is_ok(), reset == (lag > 160_000_000));
        }
    }
    let ([a, b], clock) = repeated(2, 1_000_000, true, 10_000_000)?;
    assert!(measure(&a, &b, clock).is_err());
    let ([a, b], clock) = repeated(2, 267_000_001, true, 20_000_000)?;
    measure(&a, &b, clock)?;
    let ([a, mut b], clock) = repeated(3, 161_000_000, true, 10_000_000)?;
    b["session"]["worker_run"]["max_late_request"] = json!(242);
    assert!(measure(&a, &b, clock).is_err());
    let (_, clock) = repeated(3, 161_000_000, true, 10_000_000)?;
    b["session"]["worker_run"]["rebased_late_ns"] = json!(482_999_999);
    b["session"]["worker_run"]["max_work_request"] = json!(242);
    b["session"]["worker_pacing"]["work_ns"] = json!(3_612_999_999_u64);
    measure(&a, &b, clock)?;
    Ok(())
}
