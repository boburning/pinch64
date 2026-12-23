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
fn refused(rom: &Path, arguments: &[&str], stage: &str, text: &str) {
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

fn fields(report: &Value) -> &[Value] {
    report["fields"].as_array().unwrap()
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
    let header = b"pinch64-cartridge-state 1\nrequest 3\n";
    assert!(file.starts_with(header));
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

    // The text report numbers its fields the same way.
    let output = pinch64(
        &[
            &["cartridge", "run"],
            &common[..],
            &resume,
            &[rom.to_str().unwrap()],
        ]
        .concat(),
    );
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    let restored = format!(
        "State file restored before request 3 {} bytes SHA-256 {}",
        file.len(),
        sha256_hex(&file)
    );
    assert!(text.lines().any(|line| line == restored), "{text}");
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
    // A file cut short in its machine state, in its header, and to nothing.
    for (keep, text) in [
        (file.len() - 100, "the state is damaged"),
        (file.len() / 2, "the state is damaged"),
        (40, "the state"),
        (30, "not a Pinch64 cartridge state file"),
        (0, "not a Pinch64 cartridge state file"),
    ] {
        let cut = scratch.file("cut.state", &file[..keep]);
        refuse(&rom, with(&resume(&cut)), "resume", text);
    }
    // A flipped bit in guest memory.
    let mut damaged = file.clone();
    let middle = damaged.len() / 2;
    damaged[middle] ^= 1;
    let damaged = scratch.file("damaged.state", &damaged);
    refuse(
        &rom,
        with(&resume(&damaged)),
        "resume",
        "the state is damaged",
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
        "--fields must be greater than 3",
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
    assert!(!new.exists() && !other.exists());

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
    assert!(!new.exists());

    // What cannot go on in the middle of a run is a usage error.
    let movie = scratch.0.join("run.movie");
    for extra in [
        &["--movie-out", movie.to_str().unwrap()][..],
        &["--movie", input.to_str().unwrap()],
        &["--poll-input", input.to_str().unwrap()],
        &["--verify-trace", input.to_str().unwrap()],
        &["--input-digest"],
        &["--voice-unit", "4"],
        &["--snap-station"],
        &["--pak-change", "5:1=rumble"],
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
            stderr.contains("cannot be used with"),
            "{extra:?}: {stderr}"
        );
    }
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
    assert!(file.starts_with(b"pinch64-cartridge-state 1\nrequest 0\n"));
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
        let rom = scratch.file("colours.z64", &input_rectangle_image(false));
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

        let resume = ["--state", state.to_str().unwrap()];
        let (output, resumed) = run_json(&rom, &[&rendered[..], &resume].concat());
        assert!(output.status.success(), "{resumed}");
        assert_eq!(fields(&resumed), &fields(&plain)[4..]);
        assert_eq!(rgb_digests(&resumed), digests[4..]);
        assert_eq!(resumed["state_digest"], plain["state_digest"]);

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
        let rom = scratch.file("colours.z64", &input_rectangle_image(false));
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
        // Green with a red rectangle is neither black nor white.
        let luma = report["fields"][0]["picture"]["luma"].as_u64().unwrap();
        assert!((20..200).contains(&luma), "{luma}");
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
        let moving = scratch.file("colours.z64", &input_rectangle_image(false));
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
