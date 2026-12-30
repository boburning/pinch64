// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use driver::Launch;
use std::{fs, path::PathBuf, time::Duration};

const GAME: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const BOOT: Boot<'static> = Boot {
    game: GAME,
    save: None,
    expansion: false,
};
const SPIN: Word = [0xc0, 0, 80, 0];
const FORWARD: Word = [0x80, 0, 80, 0];
const EXTREME: Word = [0x20, 0x1a, 128, 127];

/// The first request consumes two neutral samples. The next offers the
/// move but the guest only reads it at request 2. The final read is absent
/// on the withheld arm. Exact cadence and offered/received hashes differ.
fn sample(control: bool) -> (String, Value, Vec<u8>) {
    let button = if control { "8000" } else { "c000" };
    let script = format!(
        "poll-input-v1\nprogram {GAME}\nstart boot\n2 0x{button} 80 0\n3 0x201a -128 127\nend 4\n"
    );
    let movement = if control { FORWARD } else { SPIN };
    let offered = [NEUTRAL, movement, movement, EXTREME, EXTREME];
    let mut fields = vec![];
    let mut rgb = &b""[..];
    for (i, count) in [2, 0, 1, 0, usize::from(!control)].into_iter().enumerate() {
        let mut poll = if count > 0 {
            json!({"count":count,"bytes":offered[i],"guest_ticks":i*10+9})
        } else {
            Value::Null
        };
        if i == 0 {
            poll["first"] = json!({"bytes":NEUTRAL,"guest_ticks":1});
        }
        rgb = if i == 0 {
            b""
        } else if i < 3 || control {
            b"red"
        } else {
            b"tan"
        };
        let shot = json!({"capture_stage":"renderer_scanout","width":usize::from(i>0),"height":usize::from(i>0),"rgb_sha256":digest(rgb)});
        fields.push(json!({"index":i+1,"outcome":"field","ticks":(i+1)*10,"audio":null,"polls":[poll,null,null,null],"scanout":shot}));
    }
    let ports: Vec<_> = offered
        .iter()
        .flat_map(|word| [1].into_iter().chain(*word).chain([0; 15]))
        .collect();
    let report = json!({"format":"pinch64-cartridge-run","version":2,"expansion_pak":false,"halt":null,"renderer":"test",
        "cartridge_sha256":GAME,"requested_fields":5,"fields":fields,"scanout_written":true,"save":null,"save_written":false,
        "eeprom_activity":null,"state_digest":digest(b"state"),"audio":{"frames":0,"pcm_sha256":digest(&[]),"incomplete":false},
        "input":{"source":"poll_script","consumed":if control {3}else{4},"script_sha256":digest(script.as_bytes()),"error":null},
        "input_sha256":digest(&ports)});
    (script, report, [b"P6\n1 1\n255\n".as_slice(), rgb].concat())
}

fn trial(
    dest: &Path,
    baseline: Option<&Path>,
    edit: impl Fn(&str, &mut Value, &mut Vec<u8>),
) -> Result<Value> {
    let paths = [
        PathBuf::from("test"),
        PathBuf::from("game"),
        dest.to_owned(),
    ];
    let positive = [NEUTRAL, NEUTRAL, SPIN, EXTREME];
    let negative = [NEUTRAL, NEUTRAL, FORWARD, EXTREME];
    Trial {
        boot: BOOT,
        requests: 5,
        samples: &positive,
        control: Some(&negative),
        baseline,
        expected: Some(Expected {
            request: 2,
            scanout: 3,
            positive: 4,
            control: 3,
        }),
        markers: BTreeMap::new(),
        minimum: 3,
        repeats: 2,
        timeout: Duration::from_secs(480),
    }
    .run_with(&paths, |job: Launch<'_>| {
        let (script, mut report, mut ppm) = sample(job.label.starts_with("control"));
        assert_eq!(
            fs::read_to_string(job.directory.join(format!("{}.poll", job.name)))?,
            script
        );
        assert_eq!(job.requests, 5);
        assert_eq!(job.timeout, Duration::from_secs(480));
        edit(job.label, &mut report, &mut ppm);
        fs::write(
            job.directory.join(format!("{}.json", job.label)),
            serde_json::to_vec(&report)?,
        )?;
        fs::write(job.directory.join(format!("{}.ppm", job.label)), ppm)?;
        Ok(Duration::from_millis(53))
    })
}

#[test]
fn double_read_control_repeats_and_frozen_comparisons() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base");
    let result = trial(&base, None, |_, _, _| {}).unwrap();
    assert_eq!(result["positive"]["samples"], 4);
    assert_eq!(result["control"]["samples"], 3);
    assert_eq!(result["control-repeat"]["changed_request"], 2);
    assert_eq!(result["repeat"]["seconds"], 0.053);
    assert_eq!(
        result["positive"]["received_sha256"],
        digest([NEUTRAL, NEUTRAL, SPIN, EXTREME].as_flattened())
    );
    assert_eq!(result["control"]["counts_sha256"], digest(&[2, 0, 1, 0, 0]));
    assert!(trial(&base, None, |_, _, _| {}).is_err());
    trial(&dir.path().join("new"), Some(&base), |_, _, _| {}).unwrap();
    fs::write(base.join("control.poll"), b"modified").unwrap();
    let error = trial(&dir.path().join("changed"), Some(&base), |_, _, _| {}).unwrap_err();
    assert!(error.to_string().contains("changed frozen inputs"));
}

#[test]
fn repeats_compare_observed_poll_times_and_final_state_against_the_same_arm() {
    let dir = tempfile::tempdir().unwrap();
    for (i, (label, path, value, error)) in [
        (
            "repeat",
            "/fields/0/polls/0/first/guest_ticks",
            json!(2),
            "request 0: changed polls",
        ),
        (
            "control-repeat",
            "/state_digest",
            json!(digest(b"drift")),
            "changed state_digest",
        ),
        (
            "control",
            "/fields/2/polls/0/guest_ticks",
            json!(28),
            "matched timing",
        ),
        (
            "control",
            "/fields/2/polls/0/bytes/0",
            json!(192),
            "missing or different sample 2",
        ),
        (
            "control",
            "/fields/2/scanout/rgb_sha256",
            json!(digest(b"old")),
            "scanout changed before",
        ),
        (
            "positive",
            "/fields/3/scanout/rgb_sha256",
            json!(digest(b"red")),
            "expected a changed scanout",
        ),
        ("positive", "/fields/3/scanout", Value::Null, "request 3"),
        (
            "positive",
            "/input/consumed",
            json!(3),
            "expected final sample position",
        ),
        (
            "positive",
            "/input_sha256",
            json!(digest(b"bad")),
            "offered input digest",
        ),
        (
            "positive",
            "/fields/0/polls/0/first/guest_ticks",
            json!(9),
            "ambiguous tick",
        ),
        (
            "positive",
            "/fields/0/polls/0/count",
            json!(3),
            "explicit count",
        ),
        (
            "positive",
            "/fields/0/polls/0/bytes",
            json!([1]),
            "partial reply",
        ),
        ("positive", "/audio/incomplete", json!(true), "observations"),
        ("positive", "/save_written", json!(true), "export"),
    ]
    .into_iter()
    .enumerate()
    {
        let result = trial(&dir.path().join(i.to_string()), None, |arm, report, _| {
            if label == arm {
                *report.pointer_mut(path).unwrap() = value.clone();
            }
        });
        assert!(
            result.unwrap_err().to_string().contains(error),
            "{label} {path}"
        );
    }
    let result = trial(&dir.path().join("ppm"), None, |_, _, ppm| ppm.push(0));
    assert!(result.unwrap_err().to_string().contains("image differs"));
}

#[test]
fn controls_need_different_final_scanouts_and_complete_observations() {
    let positive = Run::observe(sample(false).1, BOOT).unwrap();
    let mut control = Run::observe(sample(true).1, BOOT).unwrap();
    control.report["fields"][4]["scanout"] = positive.report["fields"][4]["scanout"].clone();
    assert!(
        positive
            .check_control(&control, 2, None)
            .unwrap_err()
            .to_string()
            .contains("inconclusive")
    );
    for (name, value) in [
        ("halt", json!({})),
        ("requested_fields", json!(4)),
        ("cartridge_sha256", json!("wrong")),
        ("wider_view", json!(true)),
        ("paks", json!([])),
        ("renderer", Value::Null),
        ("save", json!({})),
    ] {
        let mut bad = sample(false).1;
        bad[name] = value;
        assert!(Run::observe(bad, BOOT).is_err(), "{name}");
    }
    let mut bad = sample(false).1;
    bad["fields"][0]["polls"][0] = json!({"bytes":[0,0,0,0],"guest_ticks":1});
    assert!(Run::observe(bad, BOOT).is_err());
}

/// Hold sample 1611 across 1,905 requests. A VI schedule, or advancing
/// by request instead of read, reaches the move at the wrong time.
#[test]
fn castle_reads_after_a_long_pause_and_the_centered_repeat_change_at_the_pinned_scanout() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ["exe".into(), "rom".into(), tmp.path().join("castle")];
    let mut samples = [NEUTRAL; 2048];
    samples[117] = [16, 0, 0, 0];
    samples[135] = [128, 0, 0, 0];
    samples[1610..1613].copy_from_slice(&[[0, 0, 1, 2], [128, 1, 128, 127], [16, 2, 127, 255]]);
    samples[2047] = [64, 0, 254, 254];
    let mut control = samples;
    control[1611..1613].copy_from_slice(&[[128, 1, 0, 0], [16, 2, 0, 0]]);
    control[2047] = [64, 0, 0, 0];
    let experiment = crate::sm64::trial(&samples, &control, true, None);
    let game = experiment.boot.game;
    let summary = experiment.run_with(&paths, |job| {
        let centered = job.name == "control";
        let words = if centered {&control} else {&samples};
        let change = if centered { "1611 0x8001 0 0\n1612 0x1002 0 0\n" } else { "1611 0x8001 -128 127\n1612 0x1002 127 -1\n" };
        let tail = if centered { "0 0" } else { "-2 -2" };
        let script = format!(
            "poll-input-v1\nprogram {game}\nstart boot\n117 0x1000 0 0\n118 0x0000 0 0\n135 0x8000 0 0\n136 0x0000 0 0\n1610 0x0000 1 2\n{change}1613 0x0000 0 0\n2047 0x4000 {tail}\nend 2048\n"
        );
        assert_eq!(fs::read_to_string(job.directory.join(format!("{}.poll", job.name)))?, script);
        assert_eq!(job.requests, 3840);
        let offered = words[..1].iter().chain(&words[2..1611])
            .chain(std::iter::repeat_n(&words[1611], 1905))
            .chain(words[1612..1774].iter().flat_map(|word| [word; 2]))
            .chain([&words[1774]]);
        let mut fields = vec![];
        let mut ports = vec![];
        let mut rgb = b"abc";
        for (i,&word) in offered.enumerate() {
            ports.extend([1].into_iter().chain(word).chain([0; 15]));
            let end = (i+1)*10;
            let mut poll = Value::Null;
            if i<1610 || (i>=3514 && i%2 == 0) {
                let tick = end - usize::from(centered && i>3514);
                poll = json!({"count":1,"bytes":word,"guest_ticks":tick});
                if i == 0 {
                    poll["count"] = json!(2);
                    poll["first"] = json!({"bytes":NEUTRAL,"guest_ticks":9});
                }
            }
            if !centered && i>=3584 { rgb = b"xyz"; }
            let shot = json!({"capture_stage":"renderer_scanout","width":1,"height":1,"rgb_sha256":digest(rgb)});
            fields.push(json!({"index":i+1,"ticks":end,"outcome":"field","polls":[poll,null,null,null],"scanout":shot,"audio":null}));
        }
        let erased = digest(&[0xff;512]);
        let report = json!({"format":"pinch64-cartridge-run","version":2,"cartridge_sha256":game,
            "expansion_pak":false,"renderer":"test","requested_fields":3840,"halt":null,
            "scanout_written":true,"fields":fields,"state_digest":digest(b"state"),
            "save_written":false,"save":{"kind":"eeprom","bytes":512,"busy":false,"changed":false,"initial_sha256":erased,"final_sha256":erased},
            "eeprom_activity":{"reads_busy":0,"writes_busy":0,"writes_accepted":0},
            "audio":{"frames":0,"incomplete":false,"pcm_sha256":digest(&[])},
            "input":{"source":"poll_script","consumed":1774,"error":null,"script_sha256":digest(script.as_bytes())},
            "input_sha256":digest(&ports)});
        fs::write(job.directory.join(format!("{}.json",job.label)),serde_json::to_vec(&report)?)?;
        fs::write(job.directory.join(format!("{}.ppm",job.label)),[b"P6\n1 1\n255\n".as_slice(),rgb].concat())?;
        Ok(Duration::from_secs(1))
    }).unwrap();
    for (name, words) in [
        ("positive", &samples),
        ("repeat", &samples),
        ("control", &control),
        ("control-repeat", &control),
    ] {
        assert_eq!(summary[name]["stick_request"], 3514);
        assert_eq!(
            summary[name]["received_sha256"],
            digest(words[..1774].as_flattened())
        );
    }
}
