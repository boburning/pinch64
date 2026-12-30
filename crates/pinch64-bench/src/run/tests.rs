// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use serde_json::json;

fn report() -> Value {
    json!({
        "format":"pinch64-cartridge-run", "version":2, "requested_fields":2, "halt":null,
        "fields":[{"index":1,"outcome":"field","ticks":3},
                  {"index":2,"outcome":"field","ticks":200,"audio":{"sha256":"2222"}}]
    })
}

pub(super) fn rsp(enabled: bool) -> Value {
    let mut result = report();
    result["rsp_blocks"] = if enabled {
        json!({"enabled":true,"runs":2,"clocks":10,"segment_calls":2,"interpreted_words":2,
            "builds":1,"compiled":1,"flushes":0,"issued":{"generated":2,"helpers":1,"jumps":1,"outside":1}})
    } else {
        json!({"enabled":false,"runs":0,"clocks":0,"segment_calls":0,"interpreted_words":0,
            "builds":0,"compiled":0,"flushes":0,"issued":{"generated":0,"helpers":0,"jumps":0,"outside":5}})
    };
    result
}

fn options() -> Options {
    Options {
        fields: 2,
        runs: 1,
        timeout: Some(Duration::from_secs(10)),
        format: Format::Json,
        baseline: None,
        rsp_blocks: vec![],
        arg: vec![],
        rom: "guest image.z64".into(),
        builds: vec!["base".into(), "candidate".into()],
    }
}

fn compare(reports: &[Value], same: bool) -> Result<Value> {
    let mut options = options();
    if reports[0].get("rsp_blocks").is_some() {
        options.arg.push("--rsp-block-stats".into());
    }
    let mut samples = reports.iter();
    let result = options.measure_with(
        |_, _| Ok(()),
        |path| {
            Ok(if same {
                "same".into()
            } else {
                path.display().to_string()
            })
        },
        |_, _, _| Ok((samples.next().unwrap().clone(), 1.)),
    )?;
    Ok(serde_json::to_value(result)?)
}

#[test]
fn ignored_metadata_typed_observations_and_bounded_json_pointers() {
    let mut old = report();
    old["host"] = json!({"os":"different"});
    old["pinch64_version"] = json!("earlier");
    let parsed = report::read(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(parsed, report());
    assert!(report::read(br#"{"format":"pinch64-cartridge-run","version":2.0}"#).is_err());

    let mut next = report();
    next["fields"][1]["audio"]["sha256"] = json!("3333");
    assert_eq!(
        compare(&[report(), next], false).unwrap_err().to_string(),
        r#"candidate: cartridge report differs from base at JSON pointer "/fields/1/audio/sha256": baseline "2222"; current "3333""#
    );
    let mut next = report();
    next.as_object_mut().unwrap().remove("halt");
    assert!(
        compare(&[report(), next], false)
            .unwrap_err()
            .to_string()
            .contains("baseline null; current <missing>")
    );
    for (a, b) in [
        (json!(false), json!(0)),
        (json!(1), json!(1.0)),
        (json!(0.), json!(-0.)),
        (json!([]), json!({})),
    ] {
        let detail =
            difference::describe(&json!({"z":1,"a~/":[a]}), &json!({"z":2,"a~/":[b]})).unwrap();
        assert!(detail.contains("/a~0~1/0"), "{detail}");
    }
    for payload in ["x", "\n\x1b", "界"] {
        let key = payload.repeat(10_000);
        let detail = difference::describe(
            &json!({key.clone():key}),
            &json!({key.clone():format!("{key}!") }),
        )
        .unwrap();
        assert!(
            detail.len() < 700
                && detail.contains("(truncated)")
                && !detail.contains(['\n', '\x1b'])
        );
    }
    let detail = difference::describe(&json!([{"payload":"private"}]), &json!([])).unwrap();
    assert!(
        detail.contains("<1 object members>; current <missing>") && !detail.contains("private")
    );
}

#[test]
fn progress_needs_a_complete_budget_or_reached_marker() {
    let mut r = report();
    r["fields"].as_array_mut().unwrap().pop();
    assert!(report::progress(&r, 2).is_err());
    r["is_viewer"] = json!({"output_found":true});
    assert_eq!(report::progress(&r, 2).unwrap().ticks, 3);
    r["halt"] = json!({});
    assert!(report::progress(&r, 2).is_err());
    r["fields"][0]["outcome"] = json!("halted");
    assert!(report::progress(&r, 2).unwrap().halted);
    for tick in [json!(0), json!(false), json!(-1), json!(3.0)] {
        r["fields"][0]["ticks"] = tick;
        assert!(report::progress(&r, 2).is_err());
    }
    let mut backward = report();
    backward["fields"][1]["ticks"] = json!(2);
    assert!(report::progress(&backward, 2).is_err());
}

#[test]
fn save_and_issue_availability_must_be_stable_per_digest() {
    let mut a = report();
    a["save"] = json!({"busy":false});
    a["eeprom_activity"] = Value::Null;
    let mut b = report();
    b["save"] = json!({});
    assert!(compare(&[a.clone(), b.clone()], false).is_ok());
    assert!(
        compare(&[a.clone(), b.clone()], true)
            .unwrap_err()
            .to_string()
            .contains("busy changed")
    );
    b["save"]["busy"] = json!(0);
    assert!(
        compare(&[a.clone(), b.clone()], false)
            .unwrap_err()
            .to_string()
            .contains("boolean")
    );
    b["save"]["busy"] = json!(false);
    b["eeprom_activity"] = json!({"writes_busy":0});
    assert!(
        compare(&[a, b], false)
            .unwrap_err()
            .to_string()
            .contains("eeprom_activity differs")
    );
    let mut legacy = rsp(true);
    legacy["rsp_blocks"]
        .as_object_mut()
        .unwrap()
        .remove("issued");
    let mut empty = rsp(true);
    empty["rsp_blocks"]["issued"] = json!({"generated":0,"helpers":0,"jumps":0,"outside":0});
    let result = compare(&[legacy.clone(), empty.clone()], false).unwrap();
    assert!(result["builds"][0]["execution_samples"][0]["rsp_total_issued"].is_null());
    assert_eq!(
        result["builds"][1]["execution_samples"][0]["rsp_total_issued"],
        0
    );
    for build in result["builds"].as_array().unwrap() {
        assert!(build["execution_samples"][0]["rsp_native_retirement_fraction"].is_null());
    }
    assert!(
        compare(&[legacy, empty.clone()], true)
            .unwrap_err()
            .to_string()
            .contains("issued availability")
    );
    assert!(
        compare(&[rsp(true), empty], false)
            .unwrap_err()
            .to_string()
            .contains("total RSP issues differ")
    );
}

#[test]
fn legacy_vector_schema_can_vary_only_between_builds() {
    let mut current = rsp(true);
    for group in [
        ["promotions", "product_words"].as_slice(),
        &["transfer_words"],
        &["sum_words"],
        &["select_words"],
        &["logic_words", "move_words"],
    ] {
        let old = current.clone();
        for key in group {
            current["rsp_blocks"][*key] = json!(0);
        }
        let pair = [old, current.clone()];
        assert!(compare(&pair, false).is_ok());
        assert!(
            compare(&pair, true)
                .unwrap_err()
                .to_string()
                .contains("vector counter availability changed")
        );
    }
}

#[test]
fn guest_issue_limit_counts_paired_words_once_in_the_due_phase() {
    for paired in [false, true] {
        for ticks in 4..=8 {
            let mut legacy = rsp(false);
            legacy["rsp_blocks"]
                .as_object_mut()
                .unwrap()
                .remove("issued");
            let mut on = rsp(true);
            if paired {
                on["rsp_blocks"] = super::rsp::tests::paired();
            }
            for report in [&mut legacy, &mut on] {
                report["fields"][1]["ticks"] = json!(ticks);
            }
            let result = compare(&[legacy, on], false);
            // Five issues need ticks 2, 3, 5, 6 and 8. With two pairs the
            // first three clocks suffice.
            if ticks < if paired { 5 } else { 8 } {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("available guest clocks")
                );
            } else {
                let outcome = result.unwrap();
                let evidence = &outcome["builds"][1]["execution_samples"][0];
                assert_eq!(evidence["rsp_total_issued"], 5);
                assert_eq!(evidence["rsp_native_retirement_fraction"], 0.4);
            }
        }
    }
    let mut a = rsp(true);
    a["rsp_blocks"] = super::rsp::tests::paired();
    let mut b = a.clone();
    b["rsp_blocks"]["issued"] = json!({"generated":1,"helpers":1,"jumps":1,"outside":2});
    for (key, value) in [
        ("runs", 2),
        ("builds", 2),
        ("compiled", 2),
        ("segment_calls", 2),
        ("clocks", 4),
        ("block_words", 5),
        ("interpreted_words", 1),
    ] {
        b["rsp_blocks"][key] = json!(value);
    }
    assert!(compare(&[a.clone(), b.clone()], false).is_ok());
    b["rsp_blocks"]["issue_pairs"] = json!(1);
    assert!(
        compare(&[a, b], false)
            .unwrap_err()
            .to_string()
            .contains("issue_pairs differs")
    );
}

#[test]
fn rotation_and_paired_baseline_preserve_each_position_even_with_repeated_paths() {
    let mut request = options();
    request.runs = 3;
    request.builds = vec!["same".into(); 3];
    request.rsp_blocks = vec![Mode::Off, Mode::Off, Mode::On];
    request.baseline = Some(2);
    let mut arrivals = vec![];
    let mut checked = 0;
    let elapsed = [4., 8., 12., 10., 5., 15., 18., 9., 6.];
    let summary = request
        .measure_with(
            |report, evidence| {
                assert_eq!(report, &self::report());
                assert_eq!(evidence["rsp_total_issued"], 5);
                checked += 1;
                Ok(())
            },
            |_| Ok("same-hash".into()),
            |command, timeout, round| {
                assert!(Path::new(command.get_program()).is_absolute());
                assert_eq!(timeout, Some(Duration::from_secs(10)));
                assert_eq!(round as usize, arrivals.len() / 3 + 1);
                assert_eq!(
                    command
                        .get_args()
                        .filter(|&arg| arg == "--rsp-block-stats")
                        .count(),
                    1
                );
                let (key, mode) = command.get_envs().next().unwrap();
                assert_eq!(key, "PINCH64_NATIVE_RSP");
                let enabled = mode.unwrap() == "1";
                arrivals.push(enabled);
                let mut sample = rsp(enabled);
                if enabled {
                    sample["rsp_blocks"]["flushes"] = json!(round);
                }
                Ok((sample, elapsed[arrivals.len() - 1]))
            },
        )
        .unwrap();
    assert_eq!(checked, 9);
    assert_eq!(
        arrivals,
        [false, false, true, false, true, false, true, false, false]
    );
    assert!(
        summary
            .text()
            .contains("3 same-round pairs, descriptive only")
    );
    let result = serde_json::to_value(summary).unwrap();
    let builds = result["builds"].as_array().unwrap();
    for (index, times) in [[4., 15., 9.], [8., 10., 6.], [12., 5., 18.]]
        .into_iter()
        .enumerate()
    {
        assert_eq!(builds[index]["wall_seconds"], json!(times));
    }
    assert_eq!(
        builds[2]["execution_samples"][2]["rsp_blocks"]["flushes"],
        3
    );
    let pairs = &result["paired_comparisons"];
    for (n, (index, dt, fractions)) in [
        (1, [-4., 5., 3.], [-0.5, 0.5, 0.5]),
        (3, [4., -5., 12.], [0.5, -0.5, 2.]),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(pairs[n]["baseline_build_index"], 2);
        assert_eq!(pairs[n]["build_index"], index);
        assert_eq!(pairs[n]["sample_count"], 3);
        assert_eq!(pairs[n]["descriptive_only"], true);
        assert_eq!(
            pairs[n]["process_wall"]["change_seconds"]["samples"],
            json!(dt)
        );
        assert_eq!(
            pairs[n]["process_wall"]["relative_change"]["samples"],
            json!(fractions)
        );
    }
}

#[test]
fn paired_median_can_worsen_while_best_improves() {
    let timed = |baseline, elapsed: &[f64]| {
        let mut request = options();
        request.runs = elapsed.len() as u32 / 2;
        request.baseline = baseline;
        let mut times = elapsed.iter();
        request.measure_with(
            |_, _| Ok(()),
            |_| Ok("same".into()),
            |_, _, _| Ok((report(), *times.next().unwrap())),
        )
    };
    let fake = [10., 5., 11., 10., 10., 12.];
    let plain = timed(None, &fake).unwrap();
    let paired = timed(Some(1), &fake).unwrap();
    assert!(paired.text().starts_with(&plain.text()));
    assert!(paired.text().contains("process wall: median change +1 s; range [-5, +2] s; median relative change +10.00%; range [-50.00%, +20.00%]"));
    let mut result = serde_json::to_value(paired).unwrap();
    assert_eq!(result["builds"][1]["best_wall_seconds"], 5.);
    let comparisons = result
        .as_object_mut()
        .unwrap()
        .remove("paired_comparisons")
        .unwrap();
    assert_eq!(result, serde_json::to_value(plain).unwrap());
    assert_eq!(
        comparisons[0]["process_wall"]["change_seconds"]["median"],
        1.
    );
    assert_eq!(
        comparisons[0]["process_wall"]["relative_change"]["median"],
        0.1
    );
    let single = timed(Some(1), &[8., 6.]).unwrap().text();
    assert!(
        single.contains("single sample, descriptive only")
            && single.contains("median relative change -25.00%")
    );
    for invalid in [0., -1., f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for samples in [[invalid, 1.], [1., invalid]] {
            assert!(timed(Some(1), &samples).is_err());
        }
    }
}

#[test]
fn denominators_belong_to_rounds_and_even_medians_average_the_two_middle_values() {
    let changes = summary::paired(&[1., 10., 100.], &[2., 8., 90.]).unwrap();
    let value = serde_json::to_value(changes).unwrap();
    assert_eq!(
        value["relative_change"],
        json!({"samples":[1.,-0.2,-0.1],"median":-0.1,"min":-0.2,"max":1.})
    );
    let even = serde_json::to_value(summary::paired(&[2., 4.], &[3., 2.]).unwrap()).unwrap();
    assert_eq!(even["relative_change"]["median"], 0.);
    assert_eq!(even["change_seconds"]["median"], -0.5);
    for (a, b) in [
        (&[][..], &[][..]),
        (&[1.], &[]),
        (&[0.], &[1.]),
        (&[1e-300], &[1e300]),
        (&[1., 1.], &[1e308, 1e308]),
    ] {
        assert!(summary::paired(a, b).is_err());
    }
}

#[test]
fn changing_an_executable_or_request_mode_invalidates_the_comparison() {
    let mut hashes = ["a", "b", "a", "changed"].into_iter();
    assert!(
        options()
            .measure_with(
                |_, _| Ok(()),
                |_| Ok(hashes.next().unwrap().into()),
                |_, _, _| Ok((report(), 1.))
            )
            .err()
            .unwrap()
            .to_string()
            .contains("executable changed")
    );
    let mut request = options();
    request.rsp_blocks = vec![Mode::Off, Mode::On];
    request.baseline = Some(2);
    assert!(
        request
            .measure_with(
                |_, _| Ok(()),
                |_| Ok("same".into()),
                |_, _, _| Ok((rsp(false), 1.))
            )
            .err()
            .unwrap()
            .to_string()
            .contains("enabled disagrees")
    );
    request.arg.push("--require-rsp-segment".into());
    assert!(request.validate().is_err());
}
