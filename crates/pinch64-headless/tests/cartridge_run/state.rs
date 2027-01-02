// SPDX-License-Identifier: GPL-3.0-or-later

//! `cartridge run` state files (`--state-out`, `--state`), pictures of
//! chosen requests (`--shots`) and `--picture-stats`.
//!
//! The uninterrupted run of the same guest and script is the expectation
//! for a run that starts from a state file: the same later fields and the
//! same final machine. A picture's signature and statistics are recomputed
//! here from the written pixels by the rule in `docs/TESTING.md`.

use super::rollback::{history_image, history_script};
use super::*;

/// What `--format json` prints for a failure before the first request.
fn startup_failure(stage: &str) -> Value {
    serde_json::json!({
        "format": "pinch64-cartridge-startup",
        "version": 1,
        "outcome": "error",
        "stage": stage,
        "requests_attempted": 0,
    })
}

/// Run and expect a startup failure at `stage` whose message has `text`.
pub(super) fn refused(rom: &Path, arguments: &[&str], stage: &str, text: &str) {
    let (output, json) = run_json(rom, arguments);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{arguments:?}: {stderr}");
    assert_eq!(json, startup_failure(stage), "{arguments:?}: {stderr}");
    assert!(stderr.contains(text), "{arguments:?}: {stderr}");
}

/// A report without the members that only the new options add.
fn without(mut report: Value, members: &[&str]) -> Value {
    for member in members {
        assert!(
            report.as_object_mut().unwrap().remove(*member).is_some(),
            "no {member}: {report}"
        );
    }
    report
}

pub(super) fn fields(report: &Value) -> &[Value] {
    report["fields"].as_array().unwrap()
}

/// The `request` and `render-scale` lines of a state file, after checking
/// its `sha256` line by the documented rule: it covers every later byte.
fn header_lines(file: &[u8]) -> [String; 2] {
    let rest = file
        .strip_prefix(b"pinch64-cartridge-state 1\nsha256 ")
        .expect("a state file's first lines");
    let (digest, covered) = rest.split_at(64);
    let covered = covered.strip_prefix(b"\n").unwrap();
    assert_eq!(std::str::from_utf8(digest).unwrap(), sha256_hex(covered));
    let mut lines = covered.splitn(3, |&byte| byte == b'\n');
    [(); 2].map(|()| String::from_utf8(lines.next().unwrap().to_vec()).unwrap())
}

/// The text report of a run, whatever its exit status.
pub(super) fn run_text(rom: &Path, arguments: &[&str]) -> (Output, String) {
    let output = pinch64(&[&["cartridge", "run"], arguments, &[rom.to_str().unwrap()]].concat());
    let text = String::from_utf8(output.stdout.clone()).unwrap();
    (output, text)
}

/// Write the state before `request` of the run `common` to a new file
/// `name`, expecting the report of the same run without it, `plain`.
fn write_state(
    scratch: &Scratch,
    rom: &Path,
    common: &[&str],
    request: u32,
    name: &str,
    plain: &Value,
) -> PathBuf {
    let state = scratch.0.join(name);
    let planned = format!("{request}={}", state.display());
    let (output, writing) = run_json(rom, &[common, &["--state-out", &planned]].concat());
    assert!(output.status.success(), "{name}: {writing}");
    assert_eq!(writing["states"][0]["status"], "written", "{name}");
    assert_eq!(&without(writing, &["states"]), plain, "{name}");
    state
}

/// Go on from `state`, written before `request`, with the run `common`,
/// and expect the later fields and the final machine of `plain`.
fn assert_continues(rom: &Path, common: &[&str], state: &Path, request: usize, plain: &Value) {
    let resume = ["--state", state.to_str().unwrap()];
    let (output, resumed) = run_json(rom, &[common, &resume].concat());
    assert!(output.status.success(), "{common:?}: {resumed}");
    assert_eq!(resumed["state"]["before_request"], request, "{common:?}");
    assert_eq!(
        fields(&resumed),
        &fields(plain)[request..],
        "{common:?}: fields"
    );
    assert_eq!(resumed["state_digest"], plain["state_digest"], "{common:?}");
}

#[test]
fn movie_from_a_state_matches_the_uninterrupted_suffix() {
    let scratch = Scratch::new("state-movie");
    let rom = scratch.file("history.z64", &history_image(false));
    let input = scratch.file("history.script", history_script(8).as_bytes());
    for (name, engine) in [("exact", &[][..]), ("fast", &["--fast"][..])] {
        let common = [
            engine,
            &[
                "--fields",
                "8",
                "--input",
                input.to_str().unwrap(),
                "--replay-trace",
            ],
        ]
        .concat();
        let (out, plain) = run_json(&rom, &common);
        assert!(out.status.success());
        let state = write_state(&scratch, &rom, &common, 3, &format!("{name}.state"), &plain);
        let original = std::fs::read(&state).unwrap();
        let resume = ["--state", state.to_str().unwrap()];
        let movie = scratch.0.join(format!("{name}.movie"));
        let path = movie.to_str().unwrap();
        let (out, record) = run_json(
            &rom,
            &[&common[..], &resume, &["--movie-out", path]].concat(),
        );
        assert!(out.status.success(), "{record}");
        assert_eq!(record["movie_out"]["requests"], 5);
        assert_eq!(fields(&record), &fields(&plain)[3..]);
        let play = [engine, &["--movie", path]].concat();
        refused(&rom, &play, "input", "requires --state");
        let text = std::fs::read_to_string(&movie).unwrap();
        let hash = sha256_hex(&original);
        assert!(text.contains(&format!("\ncheckpoint 3 {hash}\n")));
        let replay = [&play[..], &resume].concat();
        for extra in [&[][..], &["--roundtrip-after", "5"]] {
            let (out, report) = run_json(&rom, &[&replay[..], extra, &["--replay-trace"]].concat());
            assert!(out.status.success(), "{report}");
            assert_eq!(report["movie"]["result"], "complete");
            assert_eq!(report["movie"]["matched"], 5);
            assert_eq!(fields(&report), &fields(&plain)[3..]);
            assert_eq!(report["state_digest"], plain["state_digest"]);
        }
        std::fs::write(&movie, text.replace(&hash, &"0".repeat(64))).unwrap();
        refused(&rom, &replay, "input", "checkpoint does not match");
        let row = fields(&plain)[5]["replay_trace"].as_str().unwrap();
        let changed = format!(
            "5 {} {}",
            "0".repeat(64),
            row.splitn(3, ' ').nth(2).unwrap()
        );
        std::fs::write(&movie, text.replace(row, &changed)).unwrap();
        let (out, report) = run_json(&rom, &replay);
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(report["movie"]["matched"], 2);
        assert_eq!(report["movie"]["divergence"]["request"], 5);
        assert_eq!(std::fs::read(&state).unwrap(), original);
    }
}

#[test]
fn a_run_from_a_state_file_continues_as_the_uninterrupted_run() {
    let scratch = Scratch::new("state");
    let rom = scratch.file("history.z64", &history_image(false));
    let input = scratch.file("history.script", history_script(8).as_bytes());
    let common = [
        "--fields",
        "8",
        "--input",
        input.to_str().unwrap(),
        "--replay-trace",
    ];
    let (output, plain) = run_json(&rom, &common);
    assert!(output.status.success(), "{plain}");
    assert_eq!(fields(&plain).len(), 8);
    for member in ["state", "states", "shots"] {
        assert!(plain.get(member).is_none(), "{member}: {plain}");
    }
    // The guest's sound and state follow its whole input history, and
    // some of the sound comes after the state below.
    assert!(
        fields(&plain)[3..]
            .iter()
            .any(|field| field["audio"].is_object()),
        "{plain}"
    );

    // Writing a state changes nothing else in the report.
    let state = scratch.0.join("before-3.state");
    let planned = format!("3={}", state.display());
    let (output, writing) = run_json(&rom, &[&common[..], &["--state-out", &planned]].concat());
    assert!(output.status.success(), "{writing}");
    let file = std::fs::read(&state).unwrap();
    assert_eq!(header_lines(&file), ["request 3", "render-scale none"]);
    // A whole 4 MiB of RDRAM follows the header.
    assert!(file.len() > 4 << 20, "{}", file.len());
    let written = serde_json::json!({
        "before_request": 3,
        "bytes": file.len(),
        "sha256": sha256_hex(&file),
    });
    let mut listed = written.clone();
    listed["status"] = "written".into();
    assert_eq!(writing["states"], serde_json::json!([listed]));
    assert_eq!(without(writing, &["states"]), plain);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&state).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // A second process goes on at request 3 and writes a later state.
    let resume = ["--state", state.to_str().unwrap()];
    let later = scratch.0.join("before-5.state");
    let planned = format!("5={}", later.display());
    let (output, resumed) = run_json(
        &rom,
        &[&common[..], &resume, &["--state-out", &planned]].concat(),
    );
    assert!(output.status.success(), "{resumed}");
    assert_eq!(resumed["state"], written);
    assert_eq!(resumed["requested_fields"], 8);
    assert_eq!(fields(&resumed), &fields(&plain)[3..]);
    assert_eq!(fields(&resumed)[0]["index"], 4);
    assert!(
        fields(&resumed)[0]["replay_trace"]
            .as_str()
            .unwrap()
            .starts_with("3 ")
    );
    assert_eq!(resumed["state_digest"], plain["state_digest"]);
    assert_eq!(resumed["states"][0]["before_request"], 5);
    assert_eq!(resumed["states"][0]["status"], "written");

    // A state written by a run that itself started from one.
    let (output, last) = run_json(
        &rom,
        &[&common[..], &["--state", later.to_str().unwrap()]].concat(),
    );
    assert!(output.status.success(), "{last}");
    assert_eq!(last["state"]["before_request"], 5);
    assert_eq!(fields(&last), &fields(&plain)[5..]);
    assert_eq!(last["state_digest"], plain["state_digest"]);

    // A shorter continuation ends where the uninterrupted run was then.
    let short = [
        "--fields",
        "6",
        "--input",
        input.to_str().unwrap(),
        "--replay-trace",
    ];
    let (output, plain_short) = run_json(&rom, &short);
    assert!(output.status.success(), "{plain_short}");
    let (output, resumed) = run_json(&rom, &[&short[..], &resume].concat());
    assert!(output.status.success(), "{resumed}");
    assert_eq!(fields(&resumed), &fields(&plain)[3..6]);
    assert_eq!(resumed["state_digest"], plain_short["state_digest"]);

    // The text report numbers its fields the same way and names both files.
    let again = scratch.0.join("before-5-again.state");
    let planned = format!("5={}", again.display());
    let (output, text) = run_text(
        &rom,
        &[&common[..], &resume, &["--state-out", &planned]].concat(),
    );
    assert!(output.status.success(), "{text}");
    // The same state as the JSON run's, so the same bytes.
    let again = std::fs::read(&again).unwrap();
    assert!(again == std::fs::read(&later).unwrap());
    let state_lines: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with("State file "))
        .collect();
    assert_eq!(
        state_lines,
        [
            format!(
                "State file restored before request 3 {} bytes SHA-256 {}",
                file.len(),
                sha256_hex(&file)
            ),
            format!(
                "State file written before request 5 {} bytes SHA-256 {}",
                again.len(),
                sha256_hex(&again)
            ),
        ],
        "{text}"
    );
    let field_lines: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with("Field "))
        .collect();
    assert_eq!(field_lines.len(), 5, "{text}");
    assert!(field_lines[0].starts_with("Field 4 field ticks "), "{text}");
    assert!(field_lines[4].starts_with("Field 8 field ticks "), "{text}");
}

#[test]
fn a_run_without_the_new_options_reports_nothing_new() {
    let scratch = Scratch::new("state-absent");
    let rom = scratch.file("green.z64", &green_image());
    let (output, json) = run_json(&rom, &["--fields", "2"]);
    assert!(output.status.success(), "{json}");
    for member in ["state", "states", "shots"] {
        assert!(json.get(member).is_none(), "{member}: {json}");
    }
    for field in fields(&json) {
        assert!(field.get("picture").is_none(), "{field}");
    }
    let output = pinch64(&["cartridge", "run", "--fields", "2", rom.to_str().unwrap()]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        !text
            .lines()
            .any(|line| line.starts_with("State file") || line.starts_with("Shot ")),
        "{text}"
    );
    assert!(!text.contains(" picture "), "{text}");
}

#[test]
fn a_state_file_for_another_run_is_refused_before_the_first_request() {
    let scratch = Scratch::new("state-refused");
    let rom = scratch.file("history.z64", &history_image(false));
    let other = scratch.file("green.z64", &green_image());
    let input = scratch.file("history.script", history_script(8).as_bytes());
    let state = scratch.0.join("before-3.state");
    let planned = format!("3={}", state.display());
    let common = ["--fields", "8", "--input", input.to_str().unwrap()];
    let (output, writing) = run_json(&rom, &[&common[..], &["--state-out", &planned]].concat());
    assert!(output.status.success(), "{writing}");
    let file = std::fs::read(&state).unwrap();
    let resume = |path: &Path| vec!["--state".to_owned(), path.to_str().unwrap().to_owned()];
    let with = |extra: &[String]| -> Vec<String> {
        common
            .iter()
            .map(|&argument| argument.to_owned())
            .chain(extra.iter().cloned())
            .collect()
    };
    let refuse = |rom: &Path, arguments: Vec<String>, stage: &str, text: &str| {
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        refused(rom, &arguments, stage, text);
    };

    // Another image, without a script that names this one.
    refuse(
        &other,
        [vec!["--fields".to_owned(), "8".to_owned()], resume(&state)].concat(),
        "resume",
        "names a cartridge, PIF ROM or Game Boy ROM this session does not hold",
    );
    // Another memory size.
    let mut arguments = with(&resume(&state));
    arguments.push("--expansion-pak".to_owned());
    refuse(
        &rom,
        arguments,
        "resume",
        "the state was saved with other console hardware: use the --expansion-pak",
    );
    // A file cut short in its machine state, after its header, in its
    // header, in its first line, and to nothing.
    let cut_short = "the state file is damaged or was cut short";
    let header = file.len() - {
        let mut lines = file.splitn(5, |&byte| byte == b'\n');
        lines.nth(4).unwrap().len()
    };
    assert!(file[..header].ends_with(b"\nrender-scale none\n"));
    for (keep, text) in [
        (file.len() - 100, cut_short),
        (file.len() / 2, cut_short),
        (header, cut_short),
        (header - 8, cut_short),
        (26, cut_short),
        (20, "not a Pinch64 cartridge state file"),
        (0, "not a Pinch64 cartridge state file"),
    ] {
        let cut = scratch.file("cut.state", &file[..keep]);
        refuse(&rom, with(&resume(&cut)), "resume", text);
    }
    // A blank line after the header, and a flipped bit in guest memory.
    let mut padded = file.clone();
    padded.insert(header, b'\n');
    let padded = scratch.file("padded.state", &padded);
    refuse(&rom, with(&resume(&padded)), "resume", cut_short);
    let mut damaged = file.clone();
    let middle = damaged.len() / 2;
    damaged[middle] ^= 1;
    let damaged = scratch.file("damaged.state", &damaged);
    refuse(&rom, with(&resume(&damaged)), "resume", cut_short);
    // The header's request belongs to its machine state: the state before
    // request 3 does not pass for the one before request 5, or 2.
    for request in *b"52" {
        let mut moved = file.clone();
        let at = header - "3\nrender-scale none\n".len();
        assert_eq!(moved[at], b'3');
        moved[at] = request;
        assert_eq!(
            &moved[at - 8..header],
            format!("request {}\nrender-scale none\n", request as char).as_bytes()
        );
        let moved = scratch.file("moved.state", &moved);
        refuse(&rom, with(&resume(&moved)), "resume", cut_short);
    }
    // A second `render-scale` line, under a digest that holds, is named
    // as the header line it is, and not as another build's machine state.
    let lines = header - "request 3\nrender-scale none\n".len();
    let covered = [&file[lines..header], b"render-scale 2\n", &file[header..]].concat();
    let mut repeated = format!(
        "pinch64-cartridge-state 1\nsha256 {}\n",
        sha256_hex(&covered)
    )
    .into_bytes();
    repeated.extend(covered);
    let repeated = scratch.file("repeated.state", &repeated);
    refuse(
        &rom,
        with(&resume(&repeated)),
        "resume",
        "the state file's header has a line this build does not read, `render-scale 2`, after `render-scale`",
    );
    // A file past the size this command reads, without reading it all.
    let large = scratch.0.join("large.state");
    let sparse = std::fs::File::create(&large).unwrap();
    sparse.set_len((64 << 20) + 1).unwrap();
    drop(sparse);
    refuse(
        &rom,
        with(&resume(&large)),
        "resume",
        "exceeds this command's 67108864-byte read limit",
    );
    // Another version of the file's layout, and a file that is no state.
    let mut newer = file.clone();
    newer[24] = b'2';
    assert!(newer.starts_with(b"pinch64-cartridge-state 2\n"));
    let newer = scratch.file("newer.state", &newer);
    refuse(
        &rom,
        with(&resume(&newer)),
        "resume",
        "state file version 2, but this build reads version 1",
    );
    refuse(
        &rom,
        with(&resume(&input)),
        "resume",
        "not a Pinch64 cartridge state file",
    );
    refuse(
        &rom,
        with(&resume(&scratch.0.join("missing.state"))),
        "resume",
        "missing.state",
    );
    // The state already follows as many requests as the run asks for.
    refuse(
        &rom,
        [vec!["--fields".to_owned(), "3".to_owned()], resume(&state)].concat(),
        "resume",
        "the state was written before request 3, which a run of 3 requests does not reach",
    );
    // Nothing above changed the file.
    assert_eq!(std::fs::read(&state).unwrap(), file);
}

#[test]
fn a_state_file_is_a_new_file_at_a_request_the_run_reaches() {
    let scratch = Scratch::new("state-out-refused");
    let rom = scratch.file("history.z64", &history_image(false));
    let input = scratch.file("history.script", history_script(8).as_bytes());
    let common = ["--fields", "8", "--input", input.to_str().unwrap()];
    let out = |request: u32, path: &Path| format!("{request}={}", path.display());

    // An existing file is never replaced.
    let existing = scratch.file("existing.state", b"keep");
    refused(
        &rom,
        &[&common[..], &["--state-out", &out(3, &existing)]].concat(),
        "output_paths",
        "already exists; name a new file",
    );
    assert_eq!(std::fs::read(&existing).unwrap(), b"keep");
    // Nor is an input, or a file another output names.
    refused(
        &rom,
        &[&common[..], &["--state-out", &out(3, &input)]].concat(),
        "output_paths",
        "--input and --state-out both name",
    );
    let new = scratch.0.join("new.state");
    let other = scratch.0.join("other.state");
    refused(
        &rom,
        &[
            &common[..],
            &["--state-out", &out(3, &new), "--state-out", &out(4, &new)],
        ]
        .concat(),
        "output_paths",
        "--state-out and --state-out both name",
    );
    // One state for each request, inside the run.
    refused(
        &rom,
        &[
            &common[..],
            &["--state-out", &out(3, &new), "--state-out", &out(3, &other)],
        ]
        .concat(),
        "input",
        "--state-out: request 3 is given twice",
    );
    refused(
        &rom,
        &[&common[..], &["--state-out", &out(8, &new)]].concat(),
        "input",
        "--state-out request numbers must be less than the request count",
    );
    // Its directory exists before the run starts.
    let nowhere = scratch.0.join("missing").join("new.state");
    refused(
        &rom,
        &[&common[..], &["--state-out", &out(3, &nowhere)]].concat(),
        "output_paths",
        "is not an existing directory",
    );
    assert!(!new.exists() && !other.exists() && !nowhere.exists());

    // A run from a state cannot write an earlier one, or its own file.
    let state = scratch.0.join("before-3.state");
    let (output, writing) = run_json(
        &rom,
        &[&common[..], &["--state-out", &out(3, &state)]].concat(),
    );
    assert!(output.status.success(), "{writing}");
    let resume = ["--state", state.to_str().unwrap()];
    refused(
        &rom,
        &[&common[..], &resume, &["--state-out", &out(2, &new)]].concat(),
        "input",
        "--state-out: request 2 is before request 3, where --state starts this run",
    );
    refused(
        &rom,
        &[&common[..], &resume, &["--state-out", &out(4, &state)]].concat(),
        "output_paths",
        "--state and --state-out both name",
    );
    // Nor reach an earlier boundary of another option.
    refused(
        &rom,
        &[&common[..], &resume, &["--roundtrip-after", "2"]].concat(),
        "input",
        "--roundtrip-after: request 2 is before request 3, where --state starts this run",
    );
    // A boundary at the state's own request is the first thing the run does.
    let (output, json) = run_json(
        &rom,
        &[&common[..], &resume, &["--roundtrip-after", "3"]].concat(),
    );
    assert!(output.status.success(), "{json}");
    assert_eq!(json["roundtrip"]["status"], "restored");
    assert!(!new.exists());

    // What cannot go on in the middle of a run is a usage error.
    let movie = scratch.0.join("run.movie");
    for extra in [
        &["--poll-input", input.to_str().unwrap()][..],
        &["--verify-trace", input.to_str().unwrap()],
        &["--input-digest"],
        &["--voice-unit", "4"],
        &["--snap-station"],
        &["--pak-change", "5:1=rumble"],
        &["--disk-change", "5:none"],
        &["--code-record", movie.to_str().unwrap()],
    ] {
        let arguments = [
            &["cartridge", "run", "--fields", "8"],
            &resume[..],
            extra,
            &[rom.to_str().unwrap()],
        ]
        .concat();
        let output = pinch64(&arguments);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{extra:?}: {stderr}");
        assert!(
            stderr.contains("'--state <FILE>' cannot be used with"),
            "{extra:?}: {stderr}"
        );
    }
    // So is a state that no later run could go on from.
    let planned = out(3, &new);
    for extra in [
        &["--voice-unit", "4"][..],
        &["--snap-station"],
        &["--poll-input", input.to_str().unwrap()],
    ] {
        let arguments = [
            &["cartridge", "run", "--fields", "8", "--state-out"],
            &[planned.as_str()][..],
            extra,
            &[rom.to_str().unwrap()],
        ]
        .concat();
        let output = pinch64(&arguments);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{extra:?}: {stderr}");
        assert!(
            stderr.contains("'--state-out <REQUEST=FILE>' cannot be used with"),
            "{extra:?}: {stderr}"
        );
    }
    // A movie's unit is found when the movie is read.
    let voiced = scratch.0.join("voiced.movie");
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "4",
            "--voice-unit",
            "4",
            "--movie-out",
            voiced.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{json}");
    refused(
        &rom,
        &[
            "--movie",
            voiced.to_str().unwrap(),
            "--state-out",
            &out(2, &new),
        ],
        "input",
        "--state-out: the movie plugs in a Voice Recognition Unit",
    );
    assert!(!new.exists());
    for bad in ["new.state", "=new.state", "-1=new.state", "three=new.state"] {
        let output = pinch64(&[
            "cartridge",
            "run",
            "--fields",
            "8",
            "--state-out",
            bad,
            rom.to_str().unwrap(),
        ]);
        assert_eq!(output.status.code(), Some(2), "{bad}");
    }
    assert!(!movie.exists());
}

#[test]
fn a_state_the_run_does_not_reach_fails_the_run() {
    // Without a renderer this guest halts at its DPC_END store, in the
    // first request.
    let scratch = Scratch::new("state-unreached");
    let rom = scratch.file("rect.z64", &rectangle_image());
    let first = scratch.0.join("before-0.state");
    let second = scratch.0.join("before-1.state");
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "3",
            "--state-out",
            &format!("1={}", second.display()),
            "--state-out",
            &format!("0={}", first.display()),
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{json}");
    assert_eq!(fields(&json).len(), 1);
    assert_eq!(fields(&json)[0]["outcome"], "halted");
    // The state before the first request is the booted machine.
    let file = std::fs::read(&first).unwrap();
    assert_eq!(header_lines(&file), ["request 0", "render-scale none"]);
    assert_eq!(
        json["states"],
        serde_json::json!([
            {
                "before_request": 0,
                "status": "written",
                "bytes": file.len(),
                "sha256": sha256_hex(&file),
            },
            {"before_request": 1, "status": "not_reached"},
        ])
    );
    assert!(!second.exists());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let problem = format!(
        "--state-out 1={}: the run stopped before request 1",
        second.display()
    );
    assert!(stderr.contains(&problem), "{stderr}");
}

/// The command run with a file size limit of 64 KiB at most, below any
/// state, and with the signal for exceeding it ignored, so that the write
/// fails instead of ending the process. Standard output is a pipe, which
/// the limit does not concern.
#[cfg(unix)]
fn with_small_files() -> Command {
    let mut command = Command::new("sh");
    command
        .args(["-c", r#"trap '' XFSZ; ulimit -f 64; exec "$0" "$@""#])
        .arg(env!("CARGO_BIN_EXE_pinch64"));
    command
}

#[cfg(unix)]
#[test]
fn a_state_that_cannot_be_written_stops_the_run_before_its_request() {
    let scratch = Scratch::new("state-failed");
    let rom = scratch.file("history.z64", &history_image(false));
    let input = scratch.file("history.script", history_script(8).as_bytes());
    let common = ["--fields", "8", "--input", input.to_str().unwrap()];
    let (output, plain) = run_json(&rom, &common);
    assert!(output.status.success(), "{plain}");
    // The limit changes nothing of a run that writes no file.
    let (output, limited) = run_json_with(&mut with_small_files(), &rom, &common);
    assert!(output.status.success(), "{limited}");
    assert_eq!(limited, plain);

    let (first, last) = (
        scratch.0.join("before-4.state"),
        scratch.0.join("before-6.state"),
    );
    let planned = [
        "--state-out",
        &format!("6={}", last.display()),
        "--state-out",
        &format!("4={}", first.display()),
    ];
    let (output, json) = run_json_with(
        &mut with_small_files(),
        &rom,
        &[&common[..], &planned].concat(),
    );
    assert_eq!(output.status.code(), Some(1), "{json}");
    // Requests 0 to 3 ran, as in the plain run, and request 4 did not.
    assert_eq!(fields(&json), &fields(&plain)[..4]);
    assert_eq!(
        json["states"],
        serde_json::json!([
            {"before_request": 4, "status": "failed"},
            {"before_request": 6, "status": "not_reached"},
        ])
    );
    // The part that was written is not left behind.
    assert!(!first.exists() && !last.exists());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!("--state-out 4={}: ", first.display())),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!(
            "--state-out 6={}: the run stopped before request 6",
            last.display()
        )),
        "{stderr}"
    );

    // The text report says the same of each file.
    let output = with_small_files()
        .args(["cartridge", "run"])
        .args(common)
        .args(planned)
        .arg(&rom)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with("State file "))
        .collect();
    assert_eq!(
        lines,
        [
            "State file not written before request 4",
            "State file not reached before request 6",
        ],
        "{text}"
    );
    let ran = text.lines().filter(|line| line.starts_with("Field "));
    assert_eq!(ran.count(), 4, "{text}");
}

#[test]
fn a_state_keeps_the_save_and_needs_the_same_launch_choices() {
    let scratch = Scratch::new("state-launch");
    let input = scratch.file("history.script", history_script(8).as_bytes());
    let input = input.to_str().unwrap();
    let base = ["--fields", "8", "--input", input, "--replay-trace"];
    let refused_with = |rom: &Path, arguments: &[&str], state: &Path, text: &str| {
        let resume = ["--state", state.to_str().unwrap()];
        refused(rom, &[arguments, &resume].concat(), "resume", text);
    };

    // The save board: the state holds its bytes, whatever file the second
    // run boots with.
    let rom = scratch.file("saving.z64", &history_image(true));
    let seed = scratch.0.join("seed.sav");
    let (output, json) = run_json(
        &rom,
        &["--fields", "2", "--save-out", seed.to_str().unwrap()],
    );
    assert!(output.status.success(), "{json}");
    let seed_bytes = std::fs::read(&seed).unwrap();
    let blank = scratch.file("blank.sav", &vec![0; seed_bytes.len()]);
    assert_ne!(seed_bytes, std::fs::read(&blank).unwrap());
    let saved = [&base[..], &["--save", seed.to_str().unwrap()]].concat();
    let plain_save = scratch.0.join("plain.sav");
    let (output, plain) = run_json(
        &rom,
        &[&saved[..], &["--save-out", plain_save.to_str().unwrap()]].concat(),
    );
    assert!(output.status.success(), "{plain}");
    assert_eq!(plain["save"]["changed"], true, "{plain}");
    let mut plain = plain;
    plain["save_written"] = false.into();
    let state = write_state(&scratch, &rom, &saved, 3, "save.state", &plain);
    for (name, booted) in [("seed", &seed), ("blank", &blank)] {
        let out = scratch.0.join(format!("{name}-resumed.sav"));
        let (output, resumed) = run_json(
            &rom,
            &[
                &base[..],
                &["--save", booted.to_str().unwrap()],
                &["--state", state.to_str().unwrap()],
                &["--save-out", out.to_str().unwrap()],
            ]
            .concat(),
        );
        assert!(output.status.success(), "{name}: {resumed}");
        assert_eq!(fields(&resumed), &fields(&plain)[3..], "{name}");
        assert_eq!(resumed["state_digest"], plain["state_digest"], "{name}");
        assert_eq!(
            resumed["save"]["final_sha256"], plain["save"]["final_sha256"],
            "{name}"
        );
        assert!(std::fs::read(&out).unwrap() == std::fs::read(&plain_save).unwrap());
    }

    let rom = scratch.file("history.z64", &history_image(false));
    let (output, plain) = run_json(&rom, &base);
    assert!(output.status.success(), "{plain}");
    let bare = write_state(&scratch, &rom, &base, 3, "bare.state", &plain);

    // A Controller Pak: the same port accessories on both sides.
    let pak = scratch.file("card.pak", &vec![0x49; PAK_BYTES]);
    let carded = [&base[..], &["--controller-pak", pak.to_str().unwrap()]].concat();
    let (output, with_pak) = run_json(&rom, &carded);
    assert!(output.status.success(), "{with_pak}");
    let state = write_state(&scratch, &rom, &carded, 3, "pak.state", &with_pak);
    assert_continues(&rom, &carded, &state, 3, &with_pak);
    let accessories = "the state requires the same Paks and Game Boy cartridges on each port: \
                       that includes a mouse and any other accessory in a controller port";
    refused_with(&rom, &base, &state, accessories);
    refused_with(&rom, &carded, &bare, accessories);
    refused_with(
        &rom,
        &[&base[..], &["--mouse", "1"]].concat(),
        &bare,
        accessories,
    );

    // Cheats: the same codes on both sides.
    let codes = scratch.file("codes.txt", b"80003003 0063\n");
    let other = scratch.file("other.txt", b"80003003 0064\n");
    let cheated = [&base[..], &["--cheats", codes.to_str().unwrap()]].concat();
    let (output, with_cheats) = run_json(&rom, &cheated);
    assert!(output.status.success(), "{with_cheats}");
    assert!(with_cheats["cheats"]["stores"].as_u64().unwrap() > 3);
    assert_ne!(with_cheats["state_digest"], plain["state_digest"]);
    let state = write_state(&scratch, &rom, &cheated, 3, "cheats.state", &with_cheats);
    assert_continues(&rom, &cheated, &state, 3, &with_cheats);
    refused_with(&rom, &base, &state, "the state was saved with cheats");
    refused_with(
        &rom,
        &[&base[..], &["--cheats", other.to_str().unwrap()]].concat(),
        &state,
        "the state was saved with other cheats",
    );
    refused_with(&rom, &cheated, &bare, "the state was saved without cheats");

    // The Expansion Pak: 8 MiB of RDRAM on both sides.
    let expanded = [&base[..], &["--expansion-pak"]].concat();
    let (output, with_expansion) = run_json(&rom, &expanded);
    assert!(output.status.success(), "{with_expansion}");
    let state = write_state(
        &scratch,
        &rom,
        &expanded,
        3,
        "expansion.state",
        &with_expansion,
    );
    assert!(std::fs::metadata(&state).unwrap().len() > 8 << 20);
    assert_continues(&rom, &expanded, &state, 3, &with_expansion);
    refused_with(
        &rom,
        &base,
        &state,
        "the state was saved with other console hardware: use the --expansion-pak",
    );
}

#[test]
fn picture_options_need_a_renderer_and_a_valid_selection() {
    let scratch = Scratch::new("shots-usage");
    let rom = scratch.file("green.z64", &green_image());
    let dir = scratch.0.to_str().unwrap();
    for arguments in [
        // Without --render no request has a picture.
        &["--shots", dir, "--shot-fields", "0"][..],
        &["--picture-stats"],
        // Each of the pair needs the other.
        &["--render", "--shots", dir],
        &["--render", "--shot-fields", "0"],
        &["--render", "--shots", dir, "--shot-fields", ""],
        &["--render", "--shots", dir, "--shot-fields", "3..3"],
        &["--render", "--shots", dir, "--shot-fields", "0..8:0"],
        &["--render", "--shots", dir, "--shot-fields", "every:0"],
        &["--render", "--shots", dir, "--shot-fields", "1,x"],
    ] {
        let arguments = [
            &["cartridge", "run", "--fields", "2"],
            arguments,
            &[rom.to_str().unwrap()],
        ]
        .concat();
        let output = pinch64(&arguments);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{arguments:?}: {stderr}");
    }
}

#[cfg(feature = "rdp")]
mod rendered {
    use super::super::rendered::ppm;
    use super::super::rollback::input_rectangle_image;
    use super::*;

    /// Ports 1 and 2 connected. Port 1 holds the buttons whose high byte is
    /// the guest's fill colour: nothing, then all of them, two requests
    /// each, so that rows change between black and a bright colour.
    fn colour_script(fields: u32) -> String {
        let mut script = String::new();
        for field in 0..fields {
            let buttons = if field / 2 % 2 == 0 { 0 } else { 0xff00 };
            script.push_str(&format!("{field} {buttons:#06x} 0 0\n"));
            if field == 0 {
                script.push_str("0 port 2 0x0000 0 0\n");
            }
        }
        script.push_str(&format!("end {fields}\n"));
        script
    }

    /// The cells of a picture's signature by the documented rule: 32 by 24
    /// cells, each the mean, rounded down, of `(77 R + 150 G + 29 B) >> 8`
    /// over its share of the pixels.
    fn cells(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
        let mut cells = Vec::new();
        for row in 0..24 {
            for column in 0..32 {
                let (mut sum, mut count) = (0u32, 0u32);
                for y in row * height / 24..(row + 1) * height / 24 {
                    for x in column * width / 32..(column + 1) * width / 32 {
                        let at = 3 * (y * width + x) as usize;
                        let [red, green, blue] = [0, 1, 2].map(|c| u32::from(rgb[at + c]));
                        sum += (77 * red + 150 * green + 29 * blue) >> 8;
                        count += 1;
                    }
                }
                cells.push((sum / count) as u8);
            }
        }
        cells
    }

    fn signature_text(cells: &[u8]) -> String {
        let hex: String = cells.iter().map(|cell| format!("{cell:02x}")).collect();
        format!("32x24:{hex}")
    }

    /// The mean of the cells, rounded down.
    fn luma(cells: &[u8]) -> u32 {
        cells.iter().map(|&cell| u32::from(cell)).sum::<u32>() / 768
    }

    /// A hundred times the mean absolute difference of the cells, rounded up.
    fn delta(ours: &[u8], theirs: &[u8]) -> u32 {
        let sum: u32 = ours
            .iter()
            .zip(theirs)
            .map(|(&a, &b)| u32::from(a.abs_diff(b)))
            .sum();
        (100 * sum).div_ceil(768)
    }

    fn rgb_digests(report: &Value) -> Vec<&str> {
        fields(report)
            .iter()
            .map(|field| field["scanout"]["rgb_sha256"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn rendered_pictures_continue_after_a_state_file() {
        let scratch = Scratch::new("state-rendered");
        let rom = scratch.file("colours.z64", &input_rectangle_image());
        let input = scratch.file("colours.script", colour_script(10).as_bytes());
        let common = [
            "--fields",
            "10",
            "--input",
            input.to_str().unwrap(),
            "--replay-trace",
        ];
        let rendered = [&common[..], &["--render"]].concat();
        let (output, plain) = run_json(&rom, &rendered);
        assert!(output.status.success(), "{plain}");
        eprintln!("renderer: {}", plain["renderer"]);
        // The pictures after the state differ from each other and from the
        // one before it, so continuing them is not vacuous.
        let digests = rgb_digests(&plain);
        let mut later = digests[4..].to_vec();
        later.sort_unstable();
        later.dedup();
        assert!(later.len() > 1, "{digests:?}");
        assert_ne!(digests[3], digests[4]);

        let state = scratch.0.join("before-4.state");
        let planned = format!("4={}", state.display());
        let (output, writing) =
            run_json(&rom, &[&rendered[..], &["--state-out", &planned]].concat());
        assert!(output.status.success(), "{writing}");
        assert_eq!(without(writing, &["states"]), plain);
        let file = std::fs::read(&state).unwrap();
        assert_eq!(header_lines(&file), ["request 4", "render-scale 1"]);

        let resume = ["--state", state.to_str().unwrap()];
        let (output, resumed) = run_json(&rom, &[&rendered[..], &resume].concat());
        assert!(output.status.success(), "{resumed}");
        assert_eq!(fields(&resumed), &fields(&plain)[4..]);
        assert_eq!(rgb_digests(&resumed), digests[4..]);
        assert_eq!(resumed["state_digest"], plain["state_digest"]);

        let movie = scratch.0.join("colours.movie");
        let movie = movie.to_str().unwrap();
        let (output, recorded) = run_json(
            &rom,
            &[&rendered[..], &resume, &["--movie-out", movie]].concat(),
        );
        assert!(output.status.success(), "{recorded}");
        let (output, checked) = run_json(
            &rom,
            &[
                &resume[..],
                &[
                    "--movie",
                    movie,
                    "--render",
                    "--replay-trace",
                    "--roundtrip-after",
                    "6",
                ],
            ]
            .concat(),
        );
        assert!(output.status.success(), "{checked}");
        assert_eq!(checked["movie"]["matched"], 6);
        assert_eq!(fields(&checked), &fields(&plain)[4..]);

        // Picture statistics go on too, but the first picture of this
        // process has none before it to compare with.
        let stats = [&rendered[..], &["--picture-stats"]].concat();
        let (output, plain_stats) = run_json(&rom, &stats);
        assert!(output.status.success(), "{plain_stats}");
        let (output, resumed) = run_json(&rom, &[&stats[..], &resume].concat());
        assert!(output.status.success(), "{resumed}");
        let expected = &fields(&plain_stats)[4..];
        assert!(expected[0]["picture"]["delta"].as_u64().unwrap() > 0);
        let first = &fields(&resumed)[0];
        assert_eq!(first["picture"]["delta"], Value::Null);
        assert_eq!(first["picture"]["luma"], expected[0]["picture"]["luma"]);
        assert_eq!(first["scanout"], expected[0]["scanout"]);
        assert_eq!(fields(&resumed)[1..], expected[1..]);

        // The render scale is a launch choice the state is bound to: at
        // another scale the pictures would be of another size.
        let doubled = [&rendered[..], &["--render-scale", "2"]].concat();
        refused(
            &rom,
            &[&doubled[..], &resume].concat(),
            "resume",
            "the state was written with --render-scale 1, so use it",
        );
        let (output, plain_doubled) = run_json(&rom, &doubled);
        assert!(output.status.success(), "{plain_doubled}");
        assert_eq!(
            fields(&plain_doubled)[4]["scanout"]["width"],
            2 * fields(&plain)[4]["scanout"]["width"].as_u64().unwrap()
        );
        let state_doubled =
            write_state(&scratch, &rom, &doubled, 4, "doubled.state", &plain_doubled);
        let file = std::fs::read(&state_doubled).unwrap();
        assert_eq!(header_lines(&file), ["request 4", "render-scale 2"]);
        assert_continues(&rom, &doubled, &state_doubled, 4, &plain_doubled);
        refused(
            &rom,
            &[&rendered[..], &["--state", state_doubled.to_str().unwrap()]].concat(),
            "resume",
            "the state was written with --render-scale 2, so use it",
        );

        // The renderer is part of the state: both sides must agree on it.
        refused(
            &rom,
            &[&common[..], &resume].concat(),
            "resume",
            "the state was written with --render, so add it",
        );
        // Without a renderer this guest halts at its first DPC_END store,
        // so only the state before the first request can be taken.
        let unrendered = scratch.0.join("unrendered.state");
        let planned = format!("0={}", unrendered.display());
        let (_, writing) = run_json(&rom, &[&common[..], &["--state-out", &planned]].concat());
        assert_eq!(writing["states"][0]["status"], "written", "{writing}");
        refused(
            &rom,
            &[&rendered[..], &["--state", unrendered.to_str().unwrap()]].concat(),
            "resume",
            "the state was written without --render, so omit it",
        );
    }

    #[test]
    fn shots_are_the_pictures_of_the_selected_requests() {
        let scratch = Scratch::new("shots");
        let rom = scratch.file("colours.z64", &input_rectangle_image());
        let input = scratch.file("colours.script", colour_script(10).as_bytes());
        let common = [
            "--fields",
            "10",
            "--input",
            input.to_str().unwrap(),
            "--render",
        ];
        let (output, plain) = run_json(&rom, &common);
        assert!(output.status.success(), "{plain}");
        let dir = scratch.0.join("shots");
        std::fs::create_dir(&dir).unwrap();
        let shots = [
            "--shots",
            dir.to_str().unwrap(),
            "--shot-fields",
            "1,2..7:2,every:4,40",
        ];
        let (output, shot) = run_json(&rom, &[&common[..], &shots].concat());
        assert!(output.status.success(), "{shot}");
        let listed = shot["shots"].as_array().unwrap().clone();
        let requests: Vec<u64> = listed
            .iter()
            .map(|shot| shot["request"].as_u64().unwrap())
            .collect();
        assert_eq!(requests, [0, 1, 2, 4, 6, 8]);
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            requests
                .iter()
                .map(|request| format!("field-{request:06}.ppm"))
                .collect::<Vec<_>>()
        );
        let mut signatures = Vec::new();
        for (entry, name) in listed.iter().zip(&names) {
            assert_eq!(entry["file"], name.as_str());
            let request = entry["request"].as_u64().unwrap() as usize;
            let field = &fields(&plain)[request]["scanout"];
            let bytes = std::fs::read(dir.join(name)).unwrap();
            let (width, height, rgb) = ppm(&bytes);
            assert_eq!(field["width"], width);
            assert_eq!(field["height"], height);
            assert_eq!(field["rgb_sha256"], sha256_hex(rgb));
            let signature = signature_text(&cells(width, height, rgb));
            assert_eq!(entry["signature"], signature.as_str(), "request {request}");
            signatures.push(signature);
        }
        // The guest paints rows between these requests.
        assert_ne!(signatures[1], signatures[5]);
        assert_eq!(without(shot, &["shots"]), plain);

        // The same directory again: the first file exists, so the run
        // stops after its request and keeps the file.
        let before = std::fs::read(dir.join("field-000000.ppm")).unwrap();
        let (output, again) = run_json(&rom, &[&common[..], &shots].concat());
        assert_eq!(output.status.code(), Some(1), "{again}");
        assert_eq!(fields(&again).len(), 1);
        assert_eq!(again["shots"], serde_json::json!([]));
        let stderr = String::from_utf8_lossy(&output.stderr);
        let file = dir.join("field-000000.ppm");
        assert!(
            stderr.contains(&format!("--shots {}: ", file.display())),
            "{stderr}"
        );
        assert_eq!(std::fs::read(&file).unwrap(), before);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 6);

        // A run from a state numbers its shots as the whole run does.
        let state = scratch.0.join("before-3.state");
        let planned = format!("3={}", state.display());
        let (output, writing) = run_json(&rom, &[&common[..], &["--state-out", &planned]].concat());
        assert!(output.status.success(), "{writing}");
        let later = scratch.0.join("later");
        std::fs::create_dir(&later).unwrap();
        let (output, resumed) = run_json(
            &rom,
            &[
                &common[..],
                &["--state", state.to_str().unwrap()],
                &[
                    "--shots",
                    later.to_str().unwrap(),
                    "--shot-fields",
                    "every:4",
                ],
            ]
            .concat(),
        );
        assert!(output.status.success(), "{resumed}");
        assert_eq!(
            resumed["shots"],
            serde_json::json!([listed[3].clone(), listed[5].clone()])
        );
        assert_eq!(
            std::fs::read(later.join("field-000008.ppm")).unwrap(),
            std::fs::read(dir.join("field-000008.ppm")).unwrap()
        );

        // The text report lists the same pictures. Another output of the
        // run can be anywhere but in their directory.
        let text_dir = scratch.0.join("text");
        std::fs::create_dir(&text_dir).unwrap();
        let last = scratch.0.join("last.ppm");
        let (output, text) = run_text(
            &rom,
            &[
                &common[..],
                &["--shots", text_dir.to_str().unwrap()],
                &["--shot-fields", "2,8", "--scanout", last.to_str().unwrap()],
            ]
            .concat(),
        );
        assert!(output.status.success(), "{text}");
        let shot_lines: Vec<_> = text
            .lines()
            .filter(|line| line.starts_with("Shot "))
            .collect();
        let line = |shot: &Value| {
            format!(
                "Shot request {} {} {}",
                shot["request"],
                shot["file"].as_str().unwrap(),
                shot["signature"].as_str().unwrap()
            )
        };
        assert_eq!(shot_lines, [line(&listed[2]), line(&listed[5])], "{text}");
        assert!(last.exists());

        // An output that replaces its file could replace a picture that the
        // report still lists, so none may name a file in the directory,
        // however the directory is spelled.
        let empty = scratch.0.join("empty");
        std::fs::create_dir(&empty).unwrap();
        let own = "pictures need a directory of their own";
        let inside = [
            ("--scanout", empty.join("field-000003.ppm")),
            ("--scanout", empty.join("other.ppm")),
            (
                "--scanout",
                later.join("..").join("empty").join("other.ppm"),
            ),
            ("--save-out", empty.join("game.sav")),
            ("--movie-out", empty.join("run.movie")),
        ];
        for (flag, path) in &inside {
            refused(
                &rom,
                &[
                    &common[..],
                    &["--shots", empty.to_str().unwrap(), "--shot-fields", "3"],
                    &[flag, path.to_str().unwrap()],
                ]
                .concat(),
                "output_paths",
                own,
            );
        }
        let planned = format!("3={}", empty.join("before-3.state").display());
        refused(
            &rom,
            &[
                &common[..],
                &["--shots", empty.to_str().unwrap(), "--shot-fields", "3"],
                &["--state-out", &planned],
            ]
            .concat(),
            "output_paths",
            own,
        );
        #[cfg(unix)]
        {
            // A link to a file in the directory, from outside it.
            let target = empty.join("target.ppm");
            std::fs::write(&target, b"").unwrap();
            let file_link = scratch.0.join("file-link.ppm");
            std::os::unix::fs::symlink(&target, &file_link).unwrap();
            refused(
                &rom,
                &[
                    &common[..],
                    &["--shots", empty.to_str().unwrap(), "--shot-fields", "3"],
                    &["--scanout", file_link.to_str().unwrap()],
                ]
                .concat(),
                "output_paths",
                own,
            );
            std::fs::remove_file(&target).unwrap();
            // A link to the directory itself.
            let link = scratch.0.join("link");
            std::os::unix::fs::symlink(&empty, &link).unwrap();
            refused(
                &rom,
                &[
                    &common[..],
                    &["--shots", link.to_str().unwrap(), "--shot-fields", "3"],
                    &["--scanout", empty.join("other.ppm").to_str().unwrap()],
                ]
                .concat(),
                "output_paths",
                own,
            );
        }
        assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0);

        // The directory must exist before the run.
        refused(
            &rom,
            &[
                &common[..],
                &[
                    "--shots",
                    scratch.0.join("missing").to_str().unwrap(),
                    "--shot-fields",
                    "0",
                ],
            ]
            .concat(),
            "output_paths",
            "not an existing directory",
        );
    }

    /// Every field's `picture` in `report`, checked against the pictures in
    /// `dir`, one for each request. Returns the deltas.
    fn check_statistics(report: &Value, dir: &Path) -> Vec<Option<u64>> {
        let mut previous: Option<Vec<u8>> = None;
        let mut deltas = Vec::new();
        for (request, field) in fields(report).iter().enumerate() {
            let bytes = std::fs::read(dir.join(format!("field-{request:06}.ppm"))).unwrap();
            let (width, height, rgb) = ppm(&bytes);
            let cells = cells(width, height, rgb);
            let picture = &field["picture"];
            assert_eq!(picture["luma"], luma(&cells), "request {request}");
            let expected = previous.as_ref().map(|previous| delta(previous, &cells));
            assert_eq!(
                picture["delta"],
                serde_json::json!(expected),
                "request {request}"
            );
            assert_eq!(picture.as_object().unwrap().len(), 2, "{picture}");
            deltas.push(picture["delta"].as_u64());
            previous = Some(cells);
        }
        deltas
    }

    #[test]
    fn picture_statistics_tell_a_still_screen_from_a_changing_one() {
        let scratch = Scratch::new("picture-stats");
        // This guest draws once, before it starts the VI.
        let still = scratch.file("rect.z64", &rectangle_image());
        let dir = scratch.0.join("still");
        std::fs::create_dir(&dir).unwrap();
        let every = ["--shots", dir.to_str().unwrap(), "--shot-fields", "every:1"];
        let common = ["--fields", "4", "--render"];
        let (output, plain) = run_json(&still, &common);
        assert!(output.status.success(), "{plain}");
        let (output, mut report) = run_json(
            &still,
            &[&common[..], &every, &["--picture-stats"]].concat(),
        );
        assert!(output.status.success(), "{report}");
        let deltas = check_statistics(&report, &dir);
        assert_eq!(deltas, [None, Some(0), Some(0), Some(0)]);
        // The signature of the middle of this picture, derived by hand from
        // the guest. The picture is 640 by 240, so a cell is 20 pixels by
        // 10. This renderer shows the guest's 5-bit green and red as 248,
        // with the low three bits clear, so a green cell is
        // (150 * 248) >> 8 = 145 = 0x91 and a red one (77 * 248) >> 8 = 74 =
        // 0x4a. The rectangle covers x 64 to 255, so its edge columns 3 and
        // 12 hold 16 red and 4 green pixels of each 20:
        // (16 * 74 + 4 * 145) / 20 = 88 = 0x58, and columns 4 to 11 are red.
        // It covers framebuffer lines 32 to 127, shown one line lower, so
        // rows 4 to 11 are inside it from top to bottom. The outermost
        // columns and rows hold blanked pixels and are not derived here.
        let bytes = std::fs::read(dir.join("field-000000.ppm")).unwrap();
        let (width, height, rgb) = ppm(&bytes);
        assert_eq!((width, height), (640, 240));
        let pixel = |x: usize, y: usize| &rgb[3 * (y * 640 + x)..][..3];
        assert_eq!(pixel(160, 80), [248, 0, 0], "derive the rows below again");
        assert_eq!(pixel(400, 80), [0, 248, 0], "derive the rows below again");
        let signature = report["shots"][0]["signature"].as_str().unwrap();
        let rows = signature.strip_prefix("32x24:").unwrap();
        assert_eq!(rows.len(), 2 * 32 * 24);
        let middle = format!("9191{}{}{}{}", "58", "4a".repeat(8), "58", "91".repeat(18));
        for row in 4..=11 {
            let row_cells = &rows[64 * row..64 * (row + 1)];
            assert_eq!(&row_cells[2..62], middle, "row {row}");
        }
        // No cell is brighter than green, and the 64 above are red: at most
        // (704 * 145 + 64 * 74) / 768 = 139. At least: the 560 cells that
        // are neither in the outermost columns and rows nor touched by the
        // rectangle are green, and its 100 are red or brighter:
        // (560 * 145 + 100 * 74) / 768 = 115.
        let luma = report["fields"][0]["picture"]["luma"].as_u64().unwrap();
        assert!((115..=139).contains(&luma), "{luma}");
        for field in report["fields"].as_array_mut().unwrap() {
            field.as_object_mut().unwrap().remove("picture").unwrap();
        }
        assert_eq!(without(report, &["shots"]), plain);

        // The text report adds the same numbers to each field line.
        let output = pinch64(
            &[
                &["cartridge", "run"],
                &common[..],
                &["--picture-stats", still.to_str().unwrap()],
            ]
            .concat(),
        );
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        let lines: Vec<_> = text
            .lines()
            .filter(|line| line.starts_with("Field "))
            .collect();
        assert_eq!(lines.len(), 4, "{text}");
        assert!(
            lines[0].ends_with(&format!(" picture luma {luma} delta none")),
            "{text}"
        );
        assert!(
            lines[3].ends_with(&format!(" picture luma {luma} delta 0")),
            "{text}"
        );

        // This one paints rows in the colour its input chose.
        let moving = scratch.file("colours.z64", &input_rectangle_image());
        let input = scratch.file("colours.script", colour_script(10).as_bytes());
        let dir = scratch.0.join("moving");
        std::fs::create_dir(&dir).unwrap();
        let (output, report) = run_json(
            &moving,
            &[
                "--fields",
                "10",
                "--input",
                input.to_str().unwrap(),
                "--render",
                "--picture-stats",
                "--shots",
                dir.to_str().unwrap(),
                "--shot-fields",
                "0..10",
            ],
        );
        assert!(output.status.success(), "{report}");
        let deltas = check_statistics(&report, &dir);
        assert_eq!(deltas[0], None);
        assert!(deltas.iter().any(|&delta| delta > Some(0)), "{deltas:?}");
        // The same pixels are a still screen; a delta above 0 is other
        // pixels.
        let digests = rgb_digests(&report);
        for request in 1..10 {
            if digests[request] == digests[request - 1] {
                assert_eq!(deltas[request], Some(0), "request {request}");
            }
            if deltas[request] != Some(0) {
                assert_ne!(digests[request], digests[request - 1], "request {request}");
            }
        }
    }
}
