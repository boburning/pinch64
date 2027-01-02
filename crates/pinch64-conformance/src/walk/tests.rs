// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use pinch64_ci::isolated_repository;

const RUNNER: &str = "src/tests/mod.rs";
const ORIGINAL: &str = "original expectation\n";
const PATCHED: &str = "original expectation\nskip hook\n";
const COMPLETE: &str =
    "Running Good...\nFinished in 0.12s. Base: Failed 0 of 1 tests (100% success rate)\n";

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let output = isolated_repository("git", root).args(args).output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

/// A private Git checkout and authored IDs, independent of the caller's
/// worktree, installed hooks, environment and real ROM sources.
struct Fixture {
    _root: tempfile::TempDir,
    args: Options,
    revision: String,
    patch: PathBuf,
    walker: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let guest = dir.join("test source");
        fs::create_dir_all(guest.join("src/tests"))?;
        git(&guest, &["init", "-q"])?;
        fs::write(guest.join(".gitignore"), "target/\n")?;
        fs::write(
            guest.join("rust-toolchain.toml"),
            "[toolchain]\nchannel = 'nightly-2000-01-01'\n",
        )?;
        fs::write(guest.join(RUNNER), ORIGINAL)?;
        git(&guest, &["add", "."])?;
        git(
            &guest,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "-qm",
                "authored guest",
            ],
        )?;
        let revision = git(&guest, &["rev-parse", "HEAD"])?.trim().to_owned();
        fs::write(guest.join(RUNNER), PATCHED)?;
        let patch = dir.join("skip.patch");
        fs::write(&patch, git(&guest, &["diff", "--no-ext-diff"])?)?;
        let walker = dir.join("walker");
        let binary = dir.join("staged executable");
        fs::write(&walker, b"walker")?;
        fs::write(&binary, b"first build")?;
        let args = Options {
            nemu_dir: guest,
            pinch64: binary,
            out_dir: dir.join("results"),
            fields: 2,
            level: Level::Base,
            engine: Engine::Reference,
            no_render: true,
            pinch64_source: None,
            explain_stops: None,
            resume: false,
            build_timeout: 10,
            run_timeout: 20,
        };
        Ok(Self {
            _root: root,
            args,
            revision,
            patch,
            walker,
        })
    }

    fn pin(&self) -> Pin<'_> {
        Pin {
            revision: &self.revision,
            patch: &self.patch,
            walker: &self.walker,
        }
    }

    fn identity(&self) -> Result<Value> {
        identity::observe(&self.args, &self.pin())
    }

    fn runner(&self, text: &str) -> Result<()> {
        fs::write(self.args.nemu_dir.join(RUNNER), text)?;
        Ok(())
    }

    fn before_and_after(&self, expected: &str) -> Result<()> {
        let read = || -> Result<BTreeMap<_, _>> {
            fs::read_dir(&self.args.out_dir)?
                .map(|entry| {
                    let path = entry?.path();
                    Ok((path.clone(), fs::read(path)?))
                })
                .collect()
        };
        let before = read()?;
        let result = self
            .args
            .walk(&self.pin(), |_| panic!("must not run ROM"))
            .unwrap_err();
        assert!(result.to_string().contains(expected), "{result:#}");
        assert_eq!(read()?, before);
        Ok(())
    }
}

fn observed(output: &str) -> Value {
    json!({"pinch64_version":"fixture-version","host":{"os":"fixture-host"},"renderer":null,
        "timing":{"requested":{"name":"exact"},"effective":[{"event":"boot","profile":{"name":"exact"}}]},
        "cartridge_sha256":"a".repeat(64),"fields":[{"ticks":10}],"halt":null,
        "is_viewer":{"output":output,"output_found":output.contains(summary::MARKER)}})
}

#[test]
fn source_files_pin_executable_runner_patch_and_guest_options() -> Result<()> {
    let mut f = Fixture::new()?;
    let original = f.identity()?;
    assert_eq!(original["source_provenance"], "unavailable");
    fs::write(&f.args.pinch64, b"changed executable")?;
    assert_ne!(f.identity()?, original);
    fs::write(&f.args.pinch64, b"first build")?;
    fs::write(&f.walker, b"changed walker")?;
    assert_ne!(f.identity()?, original);
    fs::write(&f.walker, b"walker")?;
    let source = &f.args.nemu_dir;
    let another = source.join("untracked.rs");
    fs::write(&another, b"other expectation")?;
    let untracked = f.identity()?;
    assert_ne!(untracked, original);
    git(source, &["add", "untracked.rs"])?;
    assert_eq!(f.identity()?, untracked);
    git(source, &["reset", "-q", "HEAD", "untracked.rs"])?;
    fs::remove_file(another)?;
    fs::create_dir(source.join("target"))?;
    fs::write(source.join("target/artifact"), b"ignored")?;
    assert_eq!(f.identity()?, original);
    f.args.fields = 3;
    assert_ne!(f.identity()?, original);
    f.args.fields = 2;
    f.args.no_render = false;
    assert_ne!(f.identity()?, original);
    f.args.no_render = true;
    f.args.pinch64_source = Some("b".repeat(40));
    assert_eq!(f.identity()?["source_provenance"], "caller-supplied");
    f.args.pinch64_source = None;
    fs::write(&f.patch, format!("{}\n", fs::read_to_string(&f.patch)?))?;
    assert_ne!(f.identity()?, original);
    f.runner("original expectation\npartial hook\n")?;
    assert!(f.identity().is_err());
    f.runner(ORIGINAL)?;
    fs::remove_file(&f.patch)?;
    assert!(f.identity()?["skip_patch_sha256"].is_null());
    Ok(())
}

#[test]
fn pinned_guest_has_its_own_toolchain_and_visible_output_location() -> Result<()> {
    let f = Fixture::new()?;
    let skips = Skips::from([
        ("Another".into(), "CPU".into()),
        ("Bad".into(), "RSP".into()),
    ]);
    let cmd = f.args.guest_build(&skips)?;
    assert_eq!(cmd.get_program(), "rustup");
    assert_eq!(
        cmd.get_args().collect::<Vec<_>>(),
        [
            "run",
            "nightly-2000-01-01",
            "cargo",
            "run",
            "--locked",
            "--release",
            "-q"
        ]
    );
    let vars = cmd.get_envs().collect::<BTreeMap<_, _>>();
    use std::ffi::OsStr;
    assert_eq!(vars[OsStr::new("RUSTUP_TOOLCHAIN")], None);
    assert_eq!(
        vars[OsStr::new("NEMU64_SKIP_TESTS")],
        Some(OsStr::new("Another\nBad"))
    );
    for name in ["CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"] {
        assert_eq!(
            vars[OsStr::new(name)],
            Some(f.args.nemu_dir.join("target").as_os_str())
        );
    }
    Ok(())
}

#[test]
fn stock_run_resumes_with_no_skips_or_patch_and_preserves_prior_evidence() -> Result<()> {
    let mut f = Fixture::new()?;
    f.runner(ORIGINAL)?;
    let out = &f.args.out_dir;
    let good = observed(COMPLETE);
    let run = |skips: &Skips| {
        assert!(skips.is_empty());
        Ok(good.clone())
    };
    f.args.walk(&f.pin(), run)?;
    f.before_and_after("results already exist")?;
    let previous = fs::read(out.join("baseline.json"))?;
    f.args.resume = true;
    f.args.run_timeout += 1;
    f.args.walk(&f.pin(), run)?;
    assert_eq!(fs::read(out.join("baseline.json"))?, previous);
    let baseline = parse_json(&previous)?;
    assert_eq!(baseline["version"], 2);
    assert_eq!(baseline["observed"]["host"], good["host"]);
    assert!(baseline["observed"]["execution"].is_null());
    assert!(baseline["nemu64_test"]["skip_patch_sha256"].is_null());
    assert_eq!(baseline["tests"], json!([{"name":"Good","status":"pass"}]));
    assert_eq!(baseline["command"][3], "ROM.z64");
    Ok(())
}

#[test]
fn level_binds_build_summary_and_resume() -> Result<()> {
    let mut f = Fixture::new()?;
    assert_eq!(f.identity()?["options"]["level"], "base");
    for (level, feature, name) in [
        (Level::Timing, "timing", "Timing"),
        (Level::Cycle, "cycle", "Cycle"),
    ] {
        f.args.level = level;
        let cmd = f.args.guest_build(&Skips::new())?;
        assert!(cmd.get_args().collect::<Vec<_>>().ends_with(&[
            "--no-default-features".as_ref(),
            "--features".as_ref(),
            feature.as_ref()
        ]));
        let text = COMPLETE.replace("Base", name);
        assert!(summary::parse(COMPLETE, &Skips::new(), Some(level)).is_err());
        assert!(
            summary::parse(
                &format!("{COMPLETE}{name}: Failed 0 of 1 tests (100% success rate)\n"),
                &Skips::new(),
                Some(level)
            )
            .is_err()
        );
        summary::parse(&text, &Skips::new(), Some(level))?;
        assert_eq!(f.identity()?["options"]["level"], feature);
    }
    f.args.walk(&f.pin(), |_| {
        Ok(observed(&COMPLETE.replace("Base", "Cycle")))
    })?;
    f.args.level = Level::Timing;
    f.args.resume = true;
    f.before_and_after("cannot resume")
}

#[test]
fn engine_binds_command_report_baseline_and_resume() -> Result<()> {
    let mut f = Fixture::new()?;
    let exact = observed(COMPLETE);
    assert_eq!(f.identity()?["options"]["engine"], "reference");
    assert!(!f.args.flags().iter().any(|arg| arg == "--fast"));
    f.args.engine = Engine::Fast;
    let mut fast = exact.clone();
    fast["engine"] = json!("fast");
    fast["timing"]["requested"] = json!({"name":"fast","version":3});
    assert!(Engine::Fast.check(&fast).is_err());
    fast["timing"]["effective"]
        .as_array_mut()
        .unwrap()
        .push(json!({"event":"switch","request":0,
        "profile":{"name":"fast","version":3}}));
    assert!(Engine::Reference.check(&fast).is_err());
    assert!(f.args.walk(&f.pin(), |_| Ok(exact.clone())).is_err());
    let out = &f.args.out_dir;
    assert!(!out.join("report.json").exists());
    assert!(!out.join("baseline.json").exists());
    f.args.resume = true;
    f.args.walk(&f.pin(), |_| Ok(fast.clone()))?;
    let record = parse_json(&fs::read(out.join("baseline.json"))?)?;
    assert_eq!(record["identity"]["options"]["engine"], "fast");
    assert_eq!(record["observed"]["timing"], fast["timing"]);
    assert!(
        record["command"]
            .as_array()
            .unwrap()
            .contains(&json!("--fast"))
    );
    f.args.engine = Engine::Reference;
    f.before_and_after("cannot resume")
}

#[test]
fn mismatched_legacy_or_malformed_records_leave_all_outputs_unchanged() -> Result<()> {
    let mut f = Fixture::new()?;
    let hooked = f.identity()?;
    f.runner(ORIGINAL)?;
    let stock = f.identity()?;
    f.args.resume = true;
    fs::create_dir(&f.args.out_dir)?;
    for name in ["output.txt", "report.json", "baseline.json"] {
        fs::write(f.args.out_dir.join(name), "retained evidence")?;
    }
    let path = f.args.out_dir.join("skips.json");
    for bad in [
        r#"{"Blocked":"legacy stop"}"#,
        r#"{"format":"a","format":"b"}"#,
        "{",
    ] {
        fs::write(&path, bad)?;
        f.before_and_after("cannot resume")?;
    }
    let mut wrong = stock.clone();
    wrong["pinch64_sha256"] = json!("c".repeat(64));
    for (source, identity, skips) in [
        (ORIGINAL, &hooked, Skips::new()),
        (PATCHED, &stock, Skips::new()),
        (ORIGINAL, &wrong, Skips::new()),
        (
            ORIGINAL,
            &stock,
            Skips::from([("Bad".into(), "fabricated".into())]),
        ),
        (
            PATCHED,
            &hooked,
            Skips::from([("two\ntests".into(), "stop".into())]),
        ),
    ] {
        f.runner(source)?;
        git(&f.args.nemu_dir, &["add", RUNNER])?;
        save_skips(&path, identity, &skips)?;
        f.before_and_after("cannot resume")?;
    }
    Ok(())
}

#[test]
fn input_changes_within_a_round_cannot_publish_it() -> Result<()> {
    for changed in ["walker_sha256", "pinch64_sha256", "skip_patch_sha256"] {
        let f = Fixture::new()?;
        f.runner(ORIGINAL)?;
        let err = f
            .args
            .walk(&f.pin(), |_| {
                match changed {
                    "walker_sha256" => fs::write(&f.walker, b"replacement")?,
                    "pinch64_sha256" => fs::write(&f.args.pinch64, b"replacement")?,
                    "skip_patch_sha256" => f.runner(PATCHED)?,
                    _ => unreachable!(),
                }
                Ok(observed(COMPLETE))
            })
            .unwrap_err();
        let message = err.to_string();
        assert!(message.contains("walk inputs changed"));
        assert!(message.contains(changed), "{message}");
        assert!(!message.contains(&identity::file(&f.walker)?));
        if changed == "skip_patch_sha256" {
            assert!(message.contains("nemu64_source_sha256"), "{message}");
        }
        let out = &f.args.out_dir;
        assert_eq!(fs::read_dir(out)?.count(), 1);
        let record = parse_json(&fs::read(out.join("skips.json"))?)?;
        assert_eq!(record["skips"], json!({}));
        assert!(record["identity"]["skip_patch_sha256"].is_null());
    }
    Ok(())
}

#[test]
fn unpatched_stop_keeps_evidence_but_never_attributes_or_retries() -> Result<()> {
    let f = Fixture::new()?;
    f.runner(ORIGINAL)?;
    let report = observed("Running First...\nRunning Second...\n");
    let err = f.args.walk(&f.pin(), |_| Ok(report.clone())).unwrap_err();
    assert!(err.to_string().contains("unpatched ROM"));
    let out = &f.args.out_dir;
    assert_eq!(parse_json(&fs::read(out.join("report.json"))?)?, report);
    assert!(load_skips(&out.join("skips.json"), &f.identity()?)?.is_empty());
    assert!(!out.join("baseline.json").exists());
    Ok(())
}

#[test]
fn patched_walk_commits_stops_before_rebuild_or_optional_explanation() -> Result<()> {
    let mut f = Fixture::new()?;
    f.args.explain_stops = Some(PathBuf::from("absent-llvm-reader"));
    let expected = "unsupported_instruction: word 0x10800008 (PC 0xFFFFFFFF80001204)";
    let first = "Running Probe...\n";
    let mut count = 0;
    let err = f
        .args
        .walk(&f.pin(), |skips| {
            count += 1;
            if count == 2 {
                assert_eq!(skips["Probe"], expected);
                bail!("interrupted rebuild");
            }
            let mut report = observed(first);
            report["halt"] = json!({
                "kind": "unsupported_instruction",
                "detail": "word 0x10800008",
                "pc": "0xFFFFFFFF80001204",
                "ticks": 10
            });
            Ok(report)
        })
        .unwrap_err();
    assert_eq!(err.to_string(), "interrupted rebuild");
    let path = f.args.out_dir.join("skips.json");
    let before = fs::read(&path)?;
    f.args.resume = true;
    for bad in [
        first,
        "Skipping Probe...\nRunning Second",
        "Skipping Bad...\n",
    ] {
        assert!(f.args.walk(&f.pin(), |_| Ok(observed(bad))).is_err());
        assert_eq!(fs::read(&path)?, before);
    }
    f.args.walk(&f.pin(), |skips| {
        assert_eq!(skips["Probe"], expected);
        Ok(observed(&format!("Skipping Probe...\n{COMPLETE}")))
    })?;
    let baseline = parse_json(&fs::read(f.args.out_dir.join("baseline.json"))?)?;
    assert_eq!(
        baseline["tests"][0],
        json!({"name":"Probe","status":"blocked","stop":expected})
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn interrupted_publication_retains_the_previous_record() -> Result<()> {
    // Isolate signal handling from the parallel test runner.
    const MARK: &str = "PINCH64_CONFORMANCE_INTERRUPT_FIXTURE";
    if env::var_os(MARK).is_none() {
        let status = Command::new(env::current_exe()?)
            .args([
                "--exact",
                "walk::tests::interrupted_publication_retains_the_previous_record",
            ])
            .env(MARK, "1")
            .output()?;
        ensure!(status.status.success(), "{status:?}");
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("skips.json");
    fs::write(&path, "last record")?;
    process::listen()?;
    signal_hook::low_level::raise(signal_hook::consts::SIGINT)?;
    assert!(save_skips(&path, &json!({}), &Skips::new()).is_err());
    assert_eq!(fs::read_to_string(path)?, "last record");
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn a_host_failure_after_a_successful_build_is_never_a_guest_skip() -> Result<()> {
    use std::process::ExitStatus;
    #[cfg(unix)]
    let failed = <ExitStatus as std::os::unix::process::ExitStatusExt>::from_raw(2 << 8);
    #[cfg(windows)]
    let failed = <ExitStatus as std::os::windows::process::ExitStatusExt>::from_raw(2);
    assert_eq!(failed.code(), Some(2));

    let f = Fixture::new()?;
    let rom = f.args.nemu_dir.join(ROM);
    let mut image = vec![0; 4096];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    let text = "Running Probe...\n";
    // An otherwise complete two-field stop could be attributed with the hook.
    let report = json!({
        "format": "pinch64-cartridge-run", "version": 2, "requested_fields": 2,
        "cartridge_sha256": pinch64_artifacts::digest(&image), "halt": null,
        "fields": [{"index":1,"outcome":"field","ticks":10},{"index":2,"outcome":"field","ticks":20}],
        "is_viewer": {"output":text,"output_found":false,"dropped":0}
    });
    let mut calls = 0;
    let mut run = |program: &mut Command, _: &str, timeout: Option<u64>| {
        calls += 1;
        let (status, stdout) = match calls {
            1 => {
                assert_eq!(program.get_program(), "rustup");
                assert_eq!(timeout, Some(10));
                fs::create_dir_all(rom.parent().unwrap())?;
                fs::write(&rom, &image)?;
                (ExitStatus::default(), vec![])
            }
            2 => {
                assert_eq!(program.get_program(), f.args.pinch64.as_os_str());
                assert_eq!(timeout, Some(20));
                (failed, serde_json::to_vec(&report)?)
            }
            _ => panic!("must not retry a failed host command"),
        };
        Ok(Output {
            status,
            stdout,
            stderr: vec![],
        })
    };
    let err = f
        .args
        .walk(&f.pin(), |skips| f.args.round(skips, &mut run))
        .unwrap_err();
    assert_eq!(calls, 2);
    assert!(
        err.to_string().contains("unexpected Pinch64 exit"),
        "{err:#}"
    );
    let out = &f.args.out_dir;
    assert_eq!(fs::read_to_string(out.join("output.txt"))?, text);
    assert!(load_skips(&out.join("skips.json"), &f.identity()?)?.is_empty());
    assert!(!out.join("baseline.json").exists());
    Ok(())
}

#[test]
fn rejected_round_retains_text_without_creating_a_baseline() -> Result<()> {
    use std::process::{ExitStatus, Output};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("output.txt");
    let digest = "b".repeat(64);
    let mut good = observed(COMPLETE);
    good["cartridge_sha256"] = json!(digest);
    good["format"] = json!("pinch64-cartridge-run");
    good["version"] = json!(2);
    good["requested_fields"] = json!(2);
    good["fields"][0] = json!({"ticks":10,"index":1,"outcome":"field"});
    good["is_viewer"]["dropped"] = json!(0);
    let inspect = |value: &Value, status: ExitStatus| -> Result<Value> {
        report::inspect(
            &Output {
                status,
                stdout: serde_json::to_vec(value)?,
                stderr: vec![],
            },
            2,
            &path,
            &digest,
        )
    };
    inspect(&good, ExitStatus::default())?;
    for (pointer, new) in [
        ("/cartridge_sha256", json!("c".repeat(64))),
        ("/is_viewer/dropped", json!(1)),
        ("/is_viewer/output", json!("Running Good...\n")),
        ("/is_viewer/output_found", json!(false)),
        ("/fields/0/outcome", json!("halted")),
    ] {
        let mut bad = good.clone();
        *bad.pointer_mut(pointer).unwrap() = new;
        assert!(inspect(&bad, ExitStatus::default()).is_err());
        assert_eq!(
            fs::read_to_string(&path)?,
            bad["is_viewer"]["output"].as_str().unwrap()
        );
    }
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;
    #[cfg(windows)]
    use std::os::windows::process::ExitStatusExt;
    let failure = ExitStatus::from_raw(0x100);
    assert!(!failure.success());
    assert!(
        inspect(&good, failure)
            .unwrap_err()
            .to_string()
            .contains("unexpected Pinch64 exit")
    );
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn parse_the_ordered_base_names_on_both_engines() -> Result<()> {
    let baseline = parse_json(include_bytes!(
        "../../../../conformance/nemu64-test/baseline.json"
    ))?;
    let fast = parse_json(include_bytes!(
        "../../../../conformance/nemu64-test/baseline-fast.json"
    ))?;
    assert_eq!(baseline["identity"]["options"]["engine"], "reference");
    assert_eq!(fast["identity"]["options"]["engine"], "fast");
    assert_eq!(baseline["nemu64_test"], fast["nemu64_test"]);
    assert_eq!(baseline["nemu64_test"]["revision"], REVISION);
    for key in ["pinch64_sha256", "nemu64_source_sha256"] {
        assert_eq!(baseline["identity"][key], fast["identity"][key]);
    }
    assert_eq!(
        baseline["observed"]["cartridge_sha256"],
        fast["observed"]["cartridge_sha256"]
    );
    assert_eq!(baseline["tests"].as_array().unwrap().len(), 1120);
    assert_eq!(fast["tests"].as_array().unwrap().len(), 1120);
    let mut text = String::new();
    for entry in baseline["tests"].as_array().unwrap() {
        text.push_str(&format!("Running {}...\n", entry["name"].as_str().unwrap()));
    }
    // This is a names fixture. Future revisions can legitimately change
    // the recorded status, skip reasons or parameter counts.
    let expected = baseline["tests"].as_array().unwrap();
    text.push_str(&format!(
        "Finished in 1.00s. Base: Failed 0 of {} tests (100% success rate)\n",
        expected.len()
    ));
    let skips = Skips::new();
    let (_, ordered) = summary::parse(&text, &skips, Some(Level::Base))?;
    assert_eq!(ordered.len(), expected.len());
    for ((result, original), other) in ordered
        .iter()
        .zip(expected)
        .zip(fast["tests"].as_array().unwrap())
    {
        assert_eq!(other["name"], original["name"]);
        assert_eq!(other["occurrence"], original["occurrence"]);
        let result = json!(result);
        assert_eq!(result["name"], original["name"]);
        assert_eq!(result["occurrence"], original["occurrence"]);
    }
    Ok(())
}

#[test]
fn exact_level_records_keep_the_full_walk_and_repeated_input() -> Result<()> {
    let timing = parse_json(include_bytes!(
        "../../../../conformance/nemu64-test/baseline-timing.json"
    ))?;
    let cycle = parse_json(include_bytes!(
        "../../../../conformance/nemu64-test/baseline-cycle.json"
    ))?;
    for (record, level, count, totals) in [
        (&timing, Level::Timing, 27, "Timing: Failed 9 of 1630 tests"),
        (&cycle, Level::Cycle, 8, "Cycle: Failed 0 of 9 tests"),
    ] {
        assert_eq!(record["identity"]["options"]["level"], json!(level));
        assert_eq!(record["identity"]["options"]["engine"], "reference");
        // Timing and Cycle are still the original measurements.
        assert_eq!(
            record["nemu64_test"]["revision"],
            "2084333b19399632d9f33a734b3c053392d60b65"
        );
        Engine::Reference.check(&record["observed"])?;
        assert!(record["summary"].as_str().unwrap().contains(totals));
        let entries = record["tests"].as_array().unwrap();
        assert_eq!(entries.len(), count);
        for (index, entry) in entries.iter().enumerate() {
            if level == Level::Timing && index == 21 {
                assert_eq!(
                    entry["name"],
                    "Timing: Load from uncached (with VI disabled)"
                );
                assert_eq!(entry["status"], "fail");
                let failures = entry["failures"].as_array().unwrap();
                assert_eq!(failures.len(), 9);
                for (i, failure) in failures.iter().enumerate() {
                    assert_eq!(failure["input"], format!("a0{}00000", i.min(7)));
                }
            } else {
                assert_eq!(entry["status"], "pass");
            }
        }
    }
    assert_ne!(
        timing["observed"]["cartridge_sha256"],
        cycle["observed"]["cartridge_sha256"]
    );
    Ok(())
}
