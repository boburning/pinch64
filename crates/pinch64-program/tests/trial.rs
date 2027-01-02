// SPDX-License-Identifier: GPL-3.0-or-later

//! An authored trial whose nine independent conditions can be broken one
//! by one. The CLI tests also check child arguments, artifacts and timing.

#[path = "../../pinch64-artifacts/tests/support/mod.rs"]
mod support;

use pinch64_program::native::{Run, Trial};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command};

fn trial() -> (Trial, Run) {
    let at = json!({"retired":1000,"faults":3});
    let timing = json!({"name":"fast","version":8,"costs":{
        "line_fill_ticks":44,"slice_ticks":3072,"idle_slice_ticks":24576,"burst_instruction_ticks":1,"rsp_half_ticks":3}});
    let receipt = json!({"at":at,"starts":1,"checkpoints":1,"sha256":vec![7;32],
        "contract":{"timing":timing,"drawing_percent":100}});
    let report = json!({"state_digest":"a".repeat(64),"rom_sha256":"b".repeat(64),
        "fields":[{"at":at,"ticks":3456,"event_tick":3400}],
        "cpu":{"time":3456,"gpr":vec![0;32]},"drawing_percent":100,
        "rsp":{"compiled":50,"interpreted":1},"timing":timing});
    let plain =
        json!({"compiled":0,"interpreted":970,"stepped_inside":0,"stepped_outside":30,"by_word":0});
    let share = json!({"compiled":950,"interpreted":20,"stepped_inside":20,"stepped_outside":10,"by_word":1});
    let live = |parts: &Value, ns: u64| Run {
        status: 0,
        data: json!({"report":report,"share":parts,"thread_cpu_ns":ns}),
    };
    let replay = Run {
        status: 0,
        data: json!({"compiled":860,"interpreted":110,"stepped":30,"faults":3,
        "checkpoints":1,"execution":"untimed","recording":receipt}),
    };
    (
        Trial {
            fields: 1,
            plan: json!({}),
            logged: live(&plain, 1000),
            compiled: live(&share, 4),
            identity: receipt,
            replay,
        },
        live(&plain, 8),
    )
}

fn failures(trial: &mut Trial, expected: &[&str]) {
    trial.replay.data["recording"] = trial.identity.clone();
    let result = trial.report(Err("NoControl")).unwrap();
    let conditions = result["conditions"].as_object().unwrap();
    assert_eq!(conditions.len(), 9);
    assert_eq!(result["passed"], expected.is_empty());
    for (key, value) in conditions {
        assert_eq!(value, !expected.contains(&key.as_str()), "{key}");
    }
}

#[test]
fn rounding_cannot_admit_a_near_miss() {
    let (mut t, _) = trial();
    failures(&mut t, &[]);
    t.compiled.data["share"]["compiled"] = json!(949);
    t.compiled.data["share"]["interpreted"] = json!(21);
    failures(&mut t, &["share_reached"]);
    let n = 100_000_000_000_000_000u64;
    for run in [&mut t.compiled, &mut t.logged] {
        run.data["report"]["fields"][0]["at"]["retired"] = json!(n);
    }
    t.identity["at"]["retired"] = json!(n);
    t.logged.data["share"]["interpreted"] = json!(n - 30);
    t.compiled.data["share"]["compiled"] = json!(95 * n / 100 - 1);
    t.compiled.data["share"]["interpreted"] = json!(n / 20 - 29);
    t.replay.data["compiled"] = json!(n - 140);
    failures(&mut t, &["share_reached"]);
}

#[test]
fn check_status_each_checkpoint_retirements_faults_start_and_partitions() {
    let (mut t, _) = trial();
    t.compiled.status = 1;
    failures(&mut t, &["runs_succeeded"]);
    t.compiled.status = 0;
    t.replay.status = 1;
    failures(&mut t, &["every_checkpoint_matches", "replay_ran_compiled"]);
    t.replay.status = 0;
    t.replay.data["checkpoints"] = json!(0);
    failures(&mut t, &["every_checkpoint_matches"]);
    t.replay.data["checkpoints"] = json!(1);
    t.identity["checkpoints"] = json!(0);
    failures(&mut t, &["every_checkpoint_matches"]);
    t.identity["checkpoints"] = json!(1);
    t.identity["at"] = json!({"retired":999,"faults":4});
    failures(&mut t, &["same_instructions"]);
    let (mut t, _) = trial();
    t.replay.data["stepped"] = json!(29);
    t.replay.data["faults"] = json!(4);
    failures(&mut t, &["every_checkpoint_matches"]);
    let (mut t, _) = trial();
    t.identity["starts"] = json!(2);
    failures(&mut t, &["one_start"]);
    t.identity["starts"] = json!(1);
    t.replay.data["compiled"] = json!(485);
    t.replay.data["interpreted"] = json!(485);
    failures(&mut t, &["replay_ran_compiled"]);
    let (mut t, _) = trial();
    t.compiled.data["share"]["interpreted"] = json!(21);
    failures(&mut t, &["parts_add_up"]);
    t.compiled.data["share"]["interpreted"] = json!(20);
    t.logged.data["share"]["compiled"] = json!(1);
    t.logged.data["share"]["interpreted"] = json!(969);
    failures(&mut t, &["parts_add_up"]);
    for run in [&mut t.logged, &mut t.compiled] {
        run.data["report"]["fields"][0]["at"]["retired"] = json!(0);
        for n in run.data["share"].as_object_mut().unwrap().values_mut() {
            *n = json!(0);
        }
    }
    t.identity["at"]["retired"] = json!(0);
    for key in ["compiled", "interpreted", "stepped"] {
        t.replay.data[key] = json!(0);
    }
    failures(
        &mut t,
        &["parts_add_up", "share_reached", "replay_ran_compiled"],
    );
}

#[test]
fn complete_report_and_digest_are_independent_and_counters_are_strict() {
    let (mut t, _) = trial();
    t.logged.data["report"]["cpu"]["gpr"][1] = json!(false);
    failures(&mut t, &["report_equal"]);
    t.compiled.data["report"]["state_digest"] = json!("c".repeat(64));
    failures(&mut t, &["final_state_equal", "report_equal"]);
    t.logged.data["report"]["cpu"]["gpr"][1] = json!(0);
    for run in [&mut t.logged, &mut t.compiled] {
        run.data["report"]["state_digest"] = Value::Null;
    }
    failures(&mut t, &["final_state_equal"]);
    for bad in [
        json!(true),
        json!(1.0),
        json!("1"),
        json!(-1),
        json!(18446744073709551616.0),
    ] {
        t.replay.data["checkpoints"] = bad;
        assert!(t.report(Err("NoControl")).is_err());
    }
    let (mut t, _) = trial();
    t.compiled.data["share"]["compiled"] = json!(1001);
    t.compiled.data["share"]["interpreted"] = json!(-31);
    assert!(t.report(Err("NoControl")).is_err());
}

#[test]
fn timing_needs_matching_reports_and_positive_unlogged_samples() {
    let (t, mut control) = trial();
    for value in [Value::Null, json!(0), json!(true)] {
        control.data["thread_cpu_ns"] = value;
        assert!(t.report(Ok(&control)).unwrap()["interpreted_over_compiled"].is_null());
    }
    let (t, mut control) = trial();
    control.data["report"]["extra"] = json!(1);
    assert!(t.report(Ok(&control)).unwrap()["interpreted_over_compiled"].is_null());
    let (t, mut control) = trial();
    control.data["report"]["state_digest"] = json!("d".repeat(64));
    assert!(t.report(Ok(&control)).unwrap()["interpreted_over_compiled"].is_null());
}

struct Fixture {
    tmp: tempfile::TempDir,
    binary: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let binary = support::binary(root, "trial.rs", "fake cartridge");
        fs::write(
            root.join("image"),
            [0x80, 0x37, 0x12, 0x40]
                .into_iter()
                .chain([0; 12])
                .collect::<Vec<_>>(),
        )
        .unwrap();
        fs::write(root.join("map.toml"),"[[section]]\nname = 'a'\nrom = 4\nvram = 0x80000400\nsize = 8\nfunctions = [{ name = 'f', vram = 0x80000400, size = 8 }]\n").unwrap();
        let (trial, control) = trial();
        for (name, data) in [
            ("logged", trial.logged.data),
            ("built", trial.compiled.data),
            ("identity", trial.identity),
            ("replay", trial.replay.data),
            ("control", control.data),
        ] {
            fs::write(root.join(name), data.to_string()).unwrap();
        }
        Self { tmp, binary }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }

    fn run(&self, dir: &str, fault: &str, extra: &[&str], expected: i32) -> Value {
        fs::write(self.path("fault"), fault).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pinch64-program"));
        for key in [
            "FIELD_STOP",
            "HYBRID",
            "HYBRID_CPU",
            "BUS_LOG",
            "PICTURE",
            "RSP",
        ] {
            cmd.env(format!("PINCH64_{key}"), "9");
        }
        let out = cmd
            .args(["native-trial", "--binary"])
            .arg(&self.binary)
            .arg("--map")
            .arg(self.path("map.toml"))
            .arg("--image")
            .arg(self.path("image"))
            .arg("--work")
            .arg(self.path(dir))
            .args(["--fields", "1"])
            .args(extra)
            .arg(self.path("image"))
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(expected),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        if expected == 2 {
            assert!(out.stdout.is_empty());
            assert!(
                !String::from_utf8_lossy(&out.stderr).contains(self.tmp.path().to_str().unwrap())
            );
            return Value::Null;
        }
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["passed"], expected == 0);
        report
    }

    fn calls(&self) -> Vec<Vec<String>> {
        fs::read_to_string(self.path("calls"))
            .unwrap()
            .lines()
            .map(|s| s.split('\0').map(str::to_string).collect())
            .collect()
    }
}

#[test]
fn one_workload_with_fresh_code_and_no_inherited_options() {
    let f = Fixture::new();
    // The planner must handle a full cartridge independently of the
    // smaller limit for JSON evidence, reports and derived images.
    fs::OpenOptions::new()
        .write(true)
        .open(f.path("image"))
        .unwrap()
        .set_len(pinch64_program::LIMIT as u64 + 4)
        .unwrap();
    let result = f.run("new work", "", &[], 0);
    assert_eq!(result["interpreted_over_compiled"], 2.0);
    assert_eq!(result["replay_ran"], trial().0.replay.data);
    assert_eq!(result["thread_cpu_ns"]["interpreted_with_log"], 1000);
    assert_eq!(
        result["plan"],
        json!({"functions":1,"words":2,"outside_image":0})
    );
    let work = f.path("new work");
    let record = work.join("recording");
    assert!(!record.join("bus.log").exists());
    #[cfg(unix)]
    fn private(path: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
        if path.is_dir() {
            for file in fs::read_dir(path).unwrap() {
                private(&file.unwrap().path());
            }
        }
    }
    #[cfg(unix)]
    private(&work);
    let plan = work.join("cpu.plan");
    let rom = f.path("image");
    let run = |name: &str| {
        vec![
            name.into(),
            "cartridge".into(),
            "run".into(),
            "--fields".into(),
            "1".into(),
            rom.display().to_string(),
        ]
    };
    let mut logged = run("logged");
    logged.extend(["--record".into(), record.display().to_string()]);
    let mut built = run("built");
    built.extend(["--plan".into(), plan.display().to_string()]);
    let replay = vec![
        "replay".into(),
        "cartridge".into(),
        "bus-replay".into(),
        "--identity".into(),
        record.join("identity.json").display().to_string(),
        "--plan".into(),
        plan.display().to_string(),
        record.join("bus.log").display().to_string(),
    ];
    assert_eq!(f.calls(), [logged, built, replay, run("control")]);
}

#[test]
fn require_recorded_timing_and_untimed_replay_of_the_same_log() {
    for changed in ["logged", "built"] {
        let f = Fixture::new();
        let mut run = trial().0.logged.data;
        run["report"]["timing"]["costs"]["line_fill_ticks"] = json!(43);
        fs::write(f.path(changed), run.to_string()).unwrap();
        f.run("work", "", &[], 2);
        assert_eq!(f.calls().len(), if changed == "logged" { 1 } else { 2 });
    }
    for change in [
        "missing",
        "other",
        "short",
        "timed",
        "swapped",
        "unlinked",
        "duplicate",
    ] {
        let f = Fixture::new();
        let (mut t, _) = trial();
        match change {
            "missing" => {
                t.identity.as_object_mut().unwrap().remove("contract");
            }
            "other" => {
                t.identity["contract"]["timing"]["costs"]["burst_instruction_ticks"] = json!(true);
                t.replay.data["recording"] = t.identity.clone();
            }
            "short" => t.identity["sha256"] = json!([1, 2, 3]),
            "timed" => t.replay.data["execution"] = json!("fast"),
            "swapped" => t.replay.data["recording"]["sha256"][0] = json!(6),
            "unlinked" => {
                t.replay.data.as_object_mut().unwrap().remove("recording");
            }
            _ => {}
        }
        let mut replay = t.replay.data.to_string();
        if change == "duplicate" {
            replay.insert_str(1, "\"execution\":\"fast\",");
        }
        fs::write(f.path("identity"), t.identity.to_string()).unwrap();
        fs::write(f.path("replay"), replay).unwrap();
        f.run("work", "", &[], 2);
    }
}

#[test]
fn stale_outputs_and_extra_switches_are_refused_before_any_run() {
    let f = Fixture::new();
    fs::create_dir(f.path("existing")).unwrap();
    fs::write(f.path("existing/cpu.plan"), "private").unwrap();
    f.run("existing", "", &[], 2);
    assert_eq!(fs::read(f.path("existing/cpu.plan")).unwrap(), b"private");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(f.path("existing"), f.path("link")).unwrap();
        f.run("link", "", &[], 2);
        assert!(f.path("link").is_symlink());
    }
    for option in [
        "--fields=0",
        "--fields=4294967296",
        "--plan=old",
        "--drawing-percent=50",
        "--rsp-half-ticks=1",
        "--render",
    ] {
        f.run("other", "", &[option], 2);
    }
    assert!(!f.path("other").exists());
    assert!(!f.path("calls").exists());
}

#[test]
fn replay_failure_cannot_use_diagnostics_and_failed_live_gives_no_ratio() {
    let f = Fixture::new();
    let failed = f.run("failed", "diverged", &["--keep-log"], 1);
    assert_eq!(
        fs::read(f.path("failed/recording/bus.log")).unwrap(),
        b"recording"
    );
    assert_eq!(failed["conditions"]["every_checkpoint_matches"], false);
    assert_eq!(failed["conditions"]["replay_ran_compiled"], false);
    f.run("silent", "no counts", &[], 2);
    let failed = f.run("live", "failed live", &[], 1);
    assert_eq!(failed["conditions"]["runs_succeeded"], false);
    assert!(failed["interpreted_over_compiled"].is_null());
}

#[test]
fn faulty_controls_never_change_the_verdict() {
    let f = Fixture::new();
    for fault in ["silent", "nested", "stuck", "array", "null"] {
        if matches!(fault, "array" | "null") {
            fs::write(
                f.path("control"),
                if fault == "array" { "[]" } else { "null" },
            )
            .unwrap();
        }
        let result = f.run(&format!("work {fault}"), fault, &[], 0);
        assert!(result["interpreted_over_compiled"].is_null());
        assert_eq!(result["control"]["succeeded"], false);
        if fault == "stuck" {
            assert_eq!(result["control"]["problem"], "TimeoutExpired");
        }
    }
}
