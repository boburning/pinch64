// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
#[path = "../../../tests/support/survey.rs"]
mod fixture;

const GAME: &str = "aaaaaaaabbbbbbbbccccccccddddddddeeeeeeeeffffffff0000000011111111";

fn request(pak: bool) -> Request<'static> {
    Request {
        image: GAME,
        fields: 120,
        renderer: "test",
        expansion: false,
        script: if pak { fixture::VARIED } else { fixture::START },
        pak,
    }
}

fn plain() -> Value {
    fixture::report(GAME, false)
}

fn no_field(row: &mut Value, kind: &str) {
    row["outcome"] = json!(kind);
    row["scanout"] = Value::Null;
    row.as_object_mut().unwrap().remove("vi_memory");
}

#[test]
fn distinguish_activity_dither_interlacing_and_gaps_only_after_input() {
    let verdict = |report: &Value| classify(report, 120).unwrap();
    let mut report = plain();
    let (outcome, detail) = verdict(&report);
    assert_eq!(outcome, Outcome::Passed);
    assert!(detail.contains("RDP draws in 0 of the last 20 requests and 20 distinct pictures"));
    for row in report["fields"].as_array_mut().unwrap() {
        row["vi_memory"]["registers"][0] = json!("0x00003206");
    }
    let (outcome, detail) = verdict(&report);
    assert_eq!(outcome, Outcome::Failed);
    assert!(detail.contains("0 distinct pictures"));
    for counter in [
        "/targets/0/triangles",
        "/targets/0/fill_rectangles",
        "/targets/0/texture_rectangles",
        "/unassigned",
        "/omitted",
    ] {
        let mut draws = report.clone();
        for i in [119, 118] {
            *draws["fields"][i]["rdp_draws"]
                .pointer_mut(counter)
                .unwrap() = json!(u64::MAX);
            assert_eq!(
                verdict(&draws).0,
                if i == 119 {
                    Outcome::Failed
                } else {
                    Outcome::Passed
                }
            );
        }
    }
    for (i, row) in report["fields"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        row["vi_memory"]["registers"][0] = json!("0x0000320A");
        row["scanout"]["rgb_sha256"] = json!(digest(&[i as u8 % 2]));
    }
    assert!(verdict(&report).1.contains("2 distinct pictures"));
    report["fields"][119]["scanout"]["rgb_sha256"] = json!(digest(b"third"));
    assert_eq!(verdict(&report).0, Outcome::Passed);
    for row in &mut report["fields"].as_array_mut().unwrap()[..23] {
        no_field(row, "no_field");
    }
    assert_eq!(verdict(&report).0, Outcome::Passed);
    no_field(&mut report["fields"][23], "no_field");
    assert!(verdict(&report).1.contains("4 consecutive requests"));
    for row in report["fields"].as_array_mut().unwrap() {
        row["scanout"] = Value::Null;
        row["rdp_draws"]["omitted"] = json!(1);
    }
    assert!(verdict(&report).1.contains("No picture"));
}

#[test]
fn silence_requires_exact_sample_counts_and_agreement_with_the_complete_capture() {
    let mut report = plain();
    for row in &mut report["fields"].as_array_mut().unwrap()[60..] {
        row["audio"]["pcm_sha256"] = json!(digest(&[0; 4]));
    }
    let (outcome, detail) = classify(&report, 120).unwrap();
    assert_eq!(outcome, Outcome::Failed);
    assert!(detail.contains("60 audible requests earlier"));
    report["fields"][119]["audio"]["pcm_sha256"] = json!(digest(&[1; 4]));
    assert_eq!(classify(&report, 120).unwrap().0, Outcome::Passed);
    for row in &mut report["fields"].as_array_mut().unwrap()[..119] {
        row["audio"] = Value::Null;
    }
    report["audio"]["frames"] = json!(1);
    assert!(classify(&report, 120).is_err());
    report["audio"]["pcm_sha256"] = json!(digest(&[1; 4]));
    assert_eq!(classify(&report, 120).unwrap().0, Outcome::Passed);
    report["fields"][119]["audio"] = Value::Null;
    report["audio"]["frames"] = json!(0);
    assert!(classify(&report, 120).is_err());
    report["audio"]["pcm_sha256"] = json!(digest(&[]));
    assert_eq!(classify(&report, 120).unwrap().0, Outcome::Failed);
    report["fields"][62]
        .as_object_mut()
        .unwrap()
        .remove("audio");
    assert!(classify(&report, 120).is_err());
}

#[test]
fn only_the_exact_missing_vi_probe_can_excuse_an_ordinary_failed_exit() {
    let mut report = plain();
    let vi = &mut report["fields"][3]["vi_memory"];
    vi["physical"] = json!("0x00FFFFFE");
    vi["registers"][1] = vi["physical"].clone();
    vi["sha256"] = Value::Null;
    let problem = "--vi-memory: field 4 at 0x00FFFFFE+0x4 is not observable guest memory";
    let stderr = format!("private GPU log\n{problem}\n");
    let observed = request(false)
        .observe(&report, stderr.as_bytes(), 1)
        .unwrap();
    assert_eq!(observed.outcome, Outcome::Passed);
    assert!(
        observed
            .detail
            .contains("VI origin 0x00FFFFFE left RDRAM at request 4.")
    );
    for (reason, status) in [
        (problem.to_owned(), 0),
        (String::new(), 1),
        (format!("{stderr}--another: private error"), 1),
        (problem.replace("field 4", "field 5"), 1),
    ] {
        assert!(
            request(false)
                .observe(&report, reason.as_bytes(), status)
                .is_err()
        );
    }
}

#[test]
fn guest_halts_boot_refusals_and_harness_failures_are_different_observations() {
    let mut report = plain();
    report["fields"].as_array_mut().unwrap().truncate(1);
    no_field(&mut report["fields"][0], "halted");
    report["audio"]["frames"] = json!(1);
    report["audio"]["pcm_sha256"] = json!(digest(&[1; 4]));
    report["halt"] = json!({"kind":"stalled_tlb_fault_delivered","pc":"0x0000000080001234","detail":"private reason","ticks":10});
    let message = b"--vi-memory: no VI field started\n";
    let check = request(false);
    let result = check.observe(&report, message, 1).unwrap();
    assert_eq!(result.outcome, Outcome::Failed);
    assert_eq!(
        result.detail,
        "Halted at request 1: stalled_tlb_fault_delivered at PC 0x0000000080001234."
    );
    assert!(check.observe(&report, message, 0).is_err());
    for (name, value) in [
        ("kind", json!("render")),
        ("kind", json!("stalled_unknown_delivered")),
        ("ticks", json!(10.0)),
        ("ticks", json!(11)),
        ("pc", json!("private")),
    ] {
        let mut bad = report.clone();
        bad["halt"][name] = value;
        assert!(check.observe(&bad, message, 1).is_err());
    }
    let startup = json!({"format":"pinch64-cartridge-startup","version":1,"stage":"boot","outcome":"error","requests_attempted":0});
    assert_eq!(
        check.observe(&startup, &[], 1).unwrap().outcome,
        Outcome::Failed
    );
    assert!(check.observe(&startup, &[], 0).is_err());
    for (name, value) in [
        ("stage", json!("renderer")),
        ("version", json!(true)),
        ("requests_attempted", json!(false)),
        ("outcome", json!("unsupported")),
    ] {
        let mut bad = startup.clone();
        bad[name] = value;
        assert_eq!(
            check
                .inspect(&serde_json::to_vec(&bad).unwrap(), message, 1)
                .unwrap()
                .outcome,
            Outcome::Unusable
        );
    }
    let wrong = br#"{"format":"pinch64-cartridge-run","cartridge_sha256":"other"}"#;
    assert!(check.inspect(wrong, &[], 1).is_err());
    assert_eq!(
        check.inspect(b"{}", &[], 1).unwrap().outcome,
        Outcome::Unusable
    );
}

#[test]
fn both_routes_need_the_requested_launch_and_complete_bounded_observations() {
    let mut report = fixture::report(GAME, true);
    report["timing"]["effective"][0]["profile"]["future"] = json!(true);
    let check = request(true);
    assert_eq!(
        check.observe(&report, &[], 0).unwrap().board,
        Some(Some("EEPROM 4 Kibit".into()))
    );
    for (path, value) in [
        ("/version", json!(2.0)),
        ("/requested_fields", json!(119)),
        ("/expansion_pak", json!(0)),
        ("/renderer", json!("other")),
        ("/input/source", json!("default")),
        ("/input/script_sha256", json!(fixture::START)),
        ("/save/bytes", json!(1u64 << 50)),
        ("/save/initial_sha256", json!(digest(&[0; 512]))),
        ("/paks/0/kind", json!("rumble")),
        ("/paks/1", json!({})),
        ("/paks/0/initial_sha256", json!(digest(&[0; 32768]))),
        ("/timing_contract", json!("mixed")),
        ("/timing/schema", json!(true)),
        ("/timing/requested/costs", json!({"unknown":1})),
        ("/timing/effective/0/profile/name", json!("fast")),
        ("/timing/effective/0/request", json!(1)),
        ("/timing/effective", json!([])),
        ("/fields/119/index", json!(1)),
        ("/fields/0/index", json!(true)),
        ("/fields/119/ticks", json!(-1)),
        ("/fields/0/outcome", json!("halted")),
        ("/fields/1/outcome", json!("unknown")),
        ("/fields/0/vi_memory/length", json!(3)),
        ("/fields/0/vi_memory/registers/0", json!("1")),
        ("/fields/119/scanout/rgb_sha256", json!("z".repeat(64))),
        ("/fields/0/scanout/width", json!(65536)),
        ("/fields/119/rdp_draws/omitted", json!(-1)),
        ("/fields/119/rdp_draws/targets/0/triangles", json!(true)),
        ("/fields/119/audio/frames", json!(65535)),
        ("/fields/119/audio/frames", json!(true)),
        ("/fields/119/audio/segments", json!([])),
        ("/fields/0/audio/clocks_per_sample", json!(0)),
        ("/fields/119/audio/pcm_sha256", json!("a".repeat(63))),
        ("/fields/0/audio/incomplete", json!(true)),
        ("/audio/frames", json!(0)),
        ("/audio/incomplete", json!(true)),
        ("/audio/pcm_sha256", Value::Null),
        ("/audio/pcm_sha256", json!(digest(&[0; 4 * 120]))),
    ] {
        let target = report.pointer_mut(path).unwrap();
        let old = std::mem::replace(target, value);
        assert!(check.observe(&report, &[], 0).is_err(), "{path}");
        *report.pointer_mut(path).unwrap() = old;
    }
    for (key, value) in [
        ("render_scale", json!(2)),
        ("vi_gamma_dither", json!(false)),
        ("wider_view", json!(true)),
        ("engine", json!("fast")),
        ("buffered_eeprom", json!(true)),
        ("roundtrip", json!({})),
        ("sd_card", json!({})),
        ("is_viewer", json!({})),
        ("disk", json!({})),
        ("state", json!({})),
        ("cheats", json!({})),
        ("pak_changes", json!([])),
    ] {
        report[key] = value;
        assert!(check.observe(&report, &[], 0).is_err(), "{key}");
        report.as_object_mut().unwrap().remove(key);
    }
    report["fields"].as_array_mut().unwrap().pop();
    assert!(check.observe(&report, &[], 0).is_err());
}
