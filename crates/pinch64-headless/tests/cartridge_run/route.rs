// SPDX-License-Identifier: GPL-3.0-or-later

//! `cartridge run --route`: controller input that waits for the picture.
//!
//! The guest of the rendered tests asks a question. It shows black while
//! it counts fields, then white, the question, for six fields, and takes
//! the A button only then: its picture becomes green over blue once A is
//! held during the question, and red if the question passes first. How
//! many fields it counts is a word of guest memory, which a one-line cheat
//! file changes, so one image runs as two machines that ask at different
//! requests.
//!
//! What each request shows is read here from the pixels of its `--shots`
//! file, and the requests a route must report follow from that and from
//! the route's lines. The pictures a route looks for are written by hand
//! from the guest's colours: a 5-bit channel at full scale scans out as
//! 248, and a cell is the luma `(77 R + 150 G + 29 B) >> 8` of its pixels
//! (docs/TESTING.md). No expected picture comes from a Pinch64 signature.

use super::state::refused;
use super::*;

/// A route for the image `rom` on a grid of two cells, with these lines.
fn small_route(rom: &[u8], lines: &str) -> String {
    format!(
        "pinch64-route 1\nprogram {}\ngrid 2x1\n{lines}",
        sha256_hex(rom)
    )
}

const DOOR: &str = "wait door picture 2x1:6464 tol 0.50 max 9";

#[test]
fn a_route_that_cannot_run_is_refused_before_the_first_request() {
    let scratch = Scratch::new("route-refused");
    let image = green_image();
    let rom = scratch.file("green.z64", &image);
    let sha256 = sha256_hex(&image);
    let other = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
    let common = ["--fields", "20", "--render", "--route"];
    let good = small_route(&image, &format!("0 {DOOR}\nend 3\n"));
    let mut large = good.clone().into_bytes();
    large.resize(16 * 1024 * 1024 + 1, b'\n');
    let cases: Vec<(Vec<u8>, String)> = vec![
        // Not a route, and a later grammar.
        (
            b"0 0x8000 0 0\nend 3\n".to_vec(),
            "not a Pinch64 route file".into(),
        ),
        (
            good.replace("pinch64-route 1", "pinch64-route 2").into(),
            "route version 2, but this build reads version 1".into(),
        ),
        // Bad grammar, with its line.
        (
            small_route(&image, "0 wait door picture 2x1:6464 max 9\nend 3\n").into(),
            "line 4: expected `FIELD wait NAME picture SIG [region X0,Y0,X1,Y1] tol T [hold K] max N`".into(),
        ),
        (
            small_route(&image, &format!("0 {DOOR}\n")).into(),
            "the route has no `end FIELD` line".into(),
        ),
        (
            good.replace(&format!("program {sha256}\n"), "\n").into(),
            "the route has no `program SHA256` line".into(),
        ),
        // A picture of another grid than the route's.
        (
            small_route(&image, "0 wait door picture 1x2:6464 tol 0.50 max 9\nend 3\n").into(),
            "line 4: the picture's grid is 1x2, but the route's is 2x1".into(),
        ),
        // Two actions of one name.
        (
            small_route(&image, &format!("0 {DOOR}\n4 {DOOR}\nend 3\n")).into(),
            "line 5: the name door is given twice".into(),
        ),
        // A script line after the segment's wait field.
        (
            small_route(&image, &format!("7 0x8000 0 0\n6 {DOOR}\nend 3\n")).into(),
            "line 5: field 6 comes before an earlier line's field 7".into(),
        ),
        // The shared script parser's refusal, at the route's line.
        (
            small_route(&image, &format!("0 {DOOR}\n# press\n2 0x8000 0\nend 3\n")).into(),
            "line 6: expected `FIELD 0xBUTTONS X Y`".into(),
        ),
        // Another program.
        (
            good.replace(&sha256, other).into(),
            format!("--route: the route is for program {other}, not the loaded {sha256}"),
        ),
        (
            b"pinch64-route 1\n\xff\n".to_vec(),
            "the route is not UTF-8".into(),
        ),
        (
            large,
            "exceeds this command's 16777216-byte read limit".into(),
        ),
    ];
    for (route, reason) in cases {
        let file = scratch.file("refused.route", &route);
        let arguments = [&common[..], &[file.to_str().unwrap()]].concat();
        refused(&rom, &arguments, "input", &reason);
    }
    let missing = scratch.0.join("missing.route");
    let arguments = [&common[..], &[missing.to_str().unwrap()]].concat();
    refused(&rom, &arguments, "input", "cannot read --route");

    // The resolved script is a new file, and not the route itself.
    let route = scratch.file("good.route", good.as_bytes());
    let run = [&common[..], &[route.to_str().unwrap()]].concat();
    let kept = scratch.file("kept.script", b"keep this script");
    fn out<'a>(run: &[&'a str], path: &'a Path) -> Vec<&'a str> {
        [run, &["--route-script-out", path.to_str().unwrap()]].concat()
    }
    refused(
        &rom,
        &out(&run, &kept),
        "output_paths",
        "already exists; name a new file",
    );
    assert_eq!(std::fs::read(&kept).unwrap(), b"keep this script");
    refused(
        &rom,
        &out(&run, &route),
        "output_paths",
        "--route and --route-script-out both name",
    );
    assert_eq!(std::fs::read(&route).unwrap(), good.as_bytes());
    // It declares its start, which no run with an IS-Viewer replays.
    let new = scratch.0.join("new.script");
    refused(
        &rom,
        &[&out(&run, &new)[..], &["--is-viewer"]].concat(),
        "input",
        "--route-script-out: the resolved script declares a start without IS-Viewer",
    );
    assert!(!new.exists());
}

#[test]
fn route_options_exclude_other_inputs_and_stop_rules() {
    let scratch = Scratch::new("route-usage");
    let image = green_image();
    let rom = scratch.file("green.z64", &image);
    let route = scratch.file(
        "good.route",
        small_route(&image, &format!("0 {DOOR}\nend 3\n")).as_bytes(),
    );
    let route = route.to_str().unwrap();
    let other = scratch.file("other", b"");
    let other = other.to_str().unwrap();
    let new = scratch.0.join("new");
    let new = new.to_str().unwrap();
    for arguments in [
        // Without --render no request has a picture.
        &["--route", route][..],
        &["--render", "--route", route, "--input", other],
        &["--render", "--route", route, "--poll-input", other],
        &["--render", "--route", route, "--movie", other],
        &["--render", "--route", route, "--movie-out", new],
        &["--render", "--route", route, "--verify-trace", other],
        &["--render", "--route", route, "--roundtrip-after", "1"],
        // A state file does not say where in a route it was taken.
        &["--render", "--route", route, "--state", other],
        // One rule ends a run.
        &["--render", "--route", route, "--until-memory", "0x400:00"],
        &[
            "--render",
            "--route",
            route,
            "--is-viewer",
            "--until-output",
            "x",
        ],
        // A resolved script is of a route.
        &["--render", "--route-script-out", new],
        &["--render", "--input", other, "--route-script-out", new],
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
    assert!(!Path::new(new).exists());
}

#[test]
fn a_run_without_a_route_reports_nothing_of_one() {
    let scratch = Scratch::new("route-absent");
    let rom = scratch.file("green.z64", &green_image());
    let (output, json) = run_json(&rom, &["--fields", "2"]);
    assert!(output.status.success(), "{json}");
    assert!(json.get("route").is_none(), "{json}");
    assert_eq!(json["input"], serde_json::json!({"source": "default"}));
    let script = scratch.file("idle.script", b"0 0x0000 0 0\n");
    let (output, json) = run_json(
        &rom,
        &["--fields", "2", "--input", script.to_str().unwrap()],
    );
    assert!(output.status.success(), "{json}");
    assert!(json.get("route").is_none(), "{json}");
    assert_eq!(
        json["input"],
        serde_json::json!({"source": "script", "script_sha256": sha256_hex(b"0 0x0000 0 0\n")})
    );
    let output = pinch64(&["cartridge", "run", "--fields", "2", rom.to_str().unwrap()]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        !text
            .lines()
            .any(|line| line.starts_with("Route") || line.starts_with("Action")),
        "{text}"
    );
}

#[cfg(feature = "rdp")]
mod rendered {
    use super::super::rendered::ppm;
    use super::super::state::{fields, run_text};
    use super::*;

    /// The word that says how many fields the guest counts before it asks.
    const ASKS: u32 = 0xbc0;
    /// The fields counted so far, and the answer: 1 in time, 2 too late.
    const COUNTED: u32 = ASKS + 4;
    const ANSWER: u32 = ASKS + 8;
    /// How many fields the image counts without a cheat, and with `LATER`.
    const SOON: u32 = 4;
    const LATE_BY: u32 = 8;
    /// Sets the low byte of `ASKS` to `SOON + LATE_BY`.
    const LATER: &str = "80000BC3 000C\n";
    /// How many fields the question shows for.
    const WINDOW: u32 = 6;

    /// One 640 by 240 picture of 16-bit pixels, and the four the guest shows.
    const PICTURE: u32 = WIDTH * HEIGHT * 2;
    const COUNTING: u32 = FB;
    const QUESTION: u32 = FB + 0x8_0000;
    const RIGHT: u32 = FB + 0x10_0000;
    const TOO_LATE: u32 = FB + 0x18_0000;
    const BLUE: u16 = 0x003f;

    /// One line of [`assemble`]'s input.
    enum Asm {
        Word(u32),
        /// Names the next word.
        Label(&'static str),
        /// A branch, whose offset leads to the label.
        Branch(u32, &'static str),
    }

    /// The words of `lines`, with each branch's offset counted from its delay
    /// slot.
    fn assemble(lines: Vec<Asm>) -> Vec<u32> {
        let mut labels = std::collections::HashMap::new();
        let mut at = 0i32;
        for line in &lines {
            match line {
                Asm::Label(name) => assert!(labels.insert(*name, at).is_none(), "{name}"),
                Asm::Word(_) | Asm::Branch(..) => at += 1,
            }
        }
        let mut words = Vec::new();
        for line in lines {
            match line {
                Asm::Word(word) => words.push(word),
                Asm::Label(_) => {}
                Asm::Branch(branch, label) => {
                    let offset = labels[label] - (words.len() as i32 + 1);
                    words.push(branch | (offset as u32 & 0xffff));
                }
            }
        }
        words
    }

    /// Store `colour` in every pixel of physical `from..to`, uncached.
    fn fill(from: u32, to: u32, colour: u16) -> Vec<u32> {
        let (from, to) = (0xa000_0000 | from, 0xa000_0000 | to);
        vec![
            0x3c09_0000 | from >> 16, // t1 = from
            0x3529_0000 | from & 0xffff,
            0x3c0a_0000 | to >> 16, // t2 = to
            0x354a_0000 | to & 0xffff,
            0x3c0b_0000 | u32::from(colour), // t3 = two pixels
            0x356b_0000 | u32::from(colour),
            0xad2b_0000, // loop: sw t3, 0(t1)
            0x2529_0004, // addiu t1, t1, 4
            0x152a_fffd, // bne t1, t2, loop
            0,
        ]
    }

    /// The guest described at the top of this file. Once per field, when
    /// VI_V_CURRENT wraps, it polls the controllers, counts the field and
    /// points VI_ORIGIN at one of four pictures it drew before starting the VI.
    fn question_image() -> Vec<u8> {
        use Asm::{Branch, Label, Word};
        let mut code = Vec::new();
        // Black with the alpha bit, white, green over blue, and red.
        code.extend(fill(COUNTING, COUNTING + PICTURE, 0x0001));
        code.extend(fill(QUESTION, QUESTION + PICTURE, 0xffff));
        code.extend(fill(RIGHT, RIGHT + PICTURE / 2, GREEN));
        code.extend(fill(RIGHT + PICTURE / 2, RIGHT + PICTURE, BLUE));
        code.extend(fill(TOO_LATE, TOO_LATE + PICTURE, RED));
        code.extend(poll_four_ports());
        // Starts the VI at `FB`, which is `COUNTING`.
        code.extend(video());
        let mut lines: Vec<Asm> = code.into_iter().map(Word).collect();
        lines.extend([
            Label("field"),
            Word(0x3c08_a440), // t0 = VI
            Word(0x8d09_0010), // t1 = VI_V_CURRENT
            Label("line"),
            Word(0x0120_5025),           // t2 = t1
            Word(0x8d09_0010),           // t1 = VI_V_CURRENT
            Word(0x012a_582b),           // t3 = t1 < t2
            Branch(0x1160_0000, "line"), // beq t3, zero: no new field yet
            Word(0),
        ]);
        lines.extend(poll_four_ports().into_iter().map(Word));
        lines.extend([
            Word(0x3c0c_a000),                  // t4 = uncached RDRAM
            Word(0x8d8d_0000 | COUNTED),        // t5 = the fields counted
            Word(0x25ad_0001),                  // t5 += 1
            Word(0xad8d_0000 | COUNTED),        // store it
            Word(0x8d8e_0000 | ANSWER),         // t6 = the answer
            Word(0x918f_0000 | (REPLY + 3)),    // t7 = port 1's high button byte
            Word(0x8d8b_0000 | ASKS),           // t3 = the field that asks
            Word(0x3c19_0000 | COUNTING >> 16), // t9 = the black picture
            Branch(0x15c0_0000, "answered"),    // bne t6, zero
            Word(0x01ab_c02b),                  // t8 = t5 < t3 (delay slot)
            Branch(0x1700_0000, "show"),        // bne t8, zero: still counting
            Word(0),
            Word(0x3c19_0000 | QUESTION >> 16), // t9 = the question
            Word(0x256b_0000 | WINDOW),         // t3 += WINDOW
            Word(0x01ab_c02b),                  // t8 = t5 < t3
            Branch(0x1700_0000, "asking"),      // bne t8, zero
            Word(0),
            Word(0x240e_0002),            // t6 = 2: too late
            Branch(0x1000_0000, "latch"), // beq zero, zero
            Word(0),
            Label("asking"),
            Word(0x31ef_0080),           // t7 &= 0x80, the A button
            Branch(0x11e0_0000, "show"), // beq t7, zero: not held
            Word(0),
            Word(0x240e_0001), // t6 = 1: in time
            Label("latch"),
            Word(0xad8e_0000 | ANSWER), // store the answer
            Label("answered"),
            Word(0x2418_0001),               // t8 = 1
            Word(0x3c19_0000 | RIGHT >> 16), // t9 = green over blue
            Branch(0x11d8_0000, "show"),     // beq t6, t8
            Word(0),
            Word(0x3c19_0000 | TOO_LATE >> 16), // t9 = red
            Label("show"),
            Word(0x3c08_a440),            // t0 = VI
            Word(0xad19_0004),            // VI_ORIGIN = t9
            Branch(0x1000_0000, "field"), // beq zero, zero
            Word(0),
        ]);
        let mut data = poll_frame();
        data.resize(((ASKS - RDP_LIST) / 4) as usize, 0);
        data.push(SOON);
        image(&assemble(lines), &data)
    }

    /// What a request's picture shows.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Shown {
        Counting,
        Question,
        Right,
        TooLate,
    }

    /// What each of the first `requests` requests shows, from the pixels
    /// of the pictures in `dir`: one in the upper half and one in the
    /// lower, away from the scan-out's black border.
    fn shown(dir: &Path, requests: usize) -> Vec<Shown> {
        (0..requests)
            .map(|request| {
                let file = dir.join(format!("field-{request:06}.ppm"));
                let bytes =
                    std::fs::read(&file).unwrap_or_else(|error| panic!("{file:?}: {error}"));
                let (width, height, rgb) = ppm(&bytes);
                assert_eq!((width, height), (WIDTH, HEIGHT), "request {request}");
                let pixel = |x: u32, y: u32| -> [u8; 3] {
                    let at = 3 * (y * width + x) as usize;
                    rgb[at..at + 3].try_into().unwrap()
                };
                match (pixel(320, 60), pixel(320, 180)) {
                    ([0, 0, 0], [0, 0, 0]) => Shown::Counting,
                    ([248, 248, 248], [248, 248, 248]) => Shown::Question,
                    ([0, 248, 0], [0, 0, 248]) => Shown::Right,
                    ([248, 0, 0], [248, 0, 0]) => Shown::TooLate,
                    other => panic!("request {request} shows {other:?}"),
                }
            })
            .collect()
    }

    /// The first request that shows `picture`.
    fn first(timeline: &[Shown], picture: Shown) -> u32 {
        timeline
            .iter()
            .position(|&shown| shown == picture)
            .unwrap_or_else(|| panic!("no {picture:?} in {timeline:?}")) as u32
    }

    /// The signature of a picture whose every cell is `luma`.
    fn flat(luma: u8) -> String {
        format!("32x24:{}", format!("{luma:02x}").repeat(32 * 24))
    }

    // The lumas of the guest's colours, whose channels are 0 or 248.
    const BLACK_LUMA: u8 = 0;
    /// `(77 + 150 + 29) * 248 >> 8`.
    const WHITE_LUMA: u8 = 248;
    /// `150 * 248 >> 8`, which is `37200 >> 8`.
    const GREEN_LUMA: u8 = 145;
    /// The cells inside the scan-out's black border, which is narrower
    /// than a cell, and those of them in the rows above the middle two.
    const INSIDE: &str = "region 1,1,31,23";
    const UPPER: &str = "region 1,1,31,11";

    /// The route for the question: wait for it, then hold A for two
    /// requests, one request after the wait is over.
    fn question_route(rom: &[u8], marks: &str) -> String {
        let (black, white, green) = (flat(BLACK_LUMA), flat(WHITE_LUMA), flat(GREEN_LUMA));
        format!(
            "pinch64-route 1\n\
             program {}\n\
             # Black inside the border while the guest counts.\n\
             0 mark counting picture {black} {INSIDE} tol 1.00 max 3\n\
             2 mark asked picture {white} {INSIDE} tol 1.00 hold 3 max 40\n\
             3 wait question picture {white} {INSIDE} tol 1.00 hold 2 max 40\n\
             # Green in the upper half: the lower half is blue.\n\
             0 mark answered picture {green} {UPPER} tol 1.00 max 6\n\
             {marks}\
             1 0x8000 0 0\n\
             3 0x0000 0 0\n\
             end 6\n",
            sha256_hex(rom)
        )
    }

    /// One run of the question guest with its pictures.
    struct Played {
        output: Output,
        report: Value,
        timeline: Vec<Shown>,
    }

    /// Run `rom` for at most `budget` requests with `arguments`, writing
    /// every picture to a new directory `name`.
    fn play(scratch: &Scratch, name: &str, rom: &Path, budget: u32, arguments: &[&str]) -> Played {
        let dir = scratch.0.join(name);
        std::fs::create_dir(&dir).unwrap();
        let budget = budget.to_string();
        let common = [
            "--fields",
            &budget,
            "--render",
            "--shots",
            dir.to_str().unwrap(),
            "--shot-fields",
            "every:1",
        ];
        let (output, report) = run_json(rom, &[&common[..], arguments].concat());
        let timeline = shown(&dir, fields(&report).len());
        Played {
            output,
            report,
            timeline,
        }
    }

    fn ticks(report: &Value, request: u32) -> u64 {
        fields(report)[request as usize]["ticks"].as_u64().unwrap()
    }

    /// The report of an action that matched a picture exactly at
    /// `request`, after it was armed at `armed`.
    fn matched(report: &Value, name: &str, kind: &str, armed: u32, request: u32) -> Value {
        serde_json::json!({
            "name": name,
            "kind": kind,
            "status": "matched",
            "armed_request": armed,
            "request": request,
            "ticks": ticks(report, request),
            "distance": 0,
            "best": {"request": request, "distance": 0},
        })
    }

    #[test]
    fn one_route_answers_the_question_on_two_machines() {
        let scratch = Scratch::new("route");
        let image = question_image();
        let rom = scratch.file("question.z64", &image);
        let later = scratch.file("later.cht", LATER.as_bytes());
        let later = ["--cheats", later.to_str().unwrap()];
        let soon: [&str; 0] = [];

        // A fixed script written for the machine that asks soon: the
        // question shows at request 5 there, and A is held from request 7.
        let fixed = scratch.file("fixed.script", b"7 0x8000 0 0\n9 0x0000 0 0\n");
        let fixed = ["--input", fixed.to_str().unwrap()];
        let on_soon = play(&scratch, "fixed-soon", &rom, 10, &fixed);
        assert!(on_soon.output.status.success(), "{}", on_soon.report);
        eprintln!("renderer: {}", on_soon.report["renderer"]);
        let asked_soon = first(&on_soon.timeline, Shown::Question);
        assert!(asked_soon < 7, "{:?}", on_soon.timeline);
        assert_eq!(on_soon.timeline[9], Shown::Right, "{:?}", on_soon.timeline);
        // The other machine asks eight requests later, when the script's
        // press is long over.
        let on_later = play(
            &scratch,
            "fixed-later",
            &rom,
            21,
            &[&fixed[..], &later].concat(),
        );
        assert!(on_later.output.status.success(), "{}", on_later.report);
        let asked_later = first(&on_later.timeline, Shown::Question);
        assert_eq!(asked_later, asked_soon + LATE_BY, "{:?}", on_later.timeline);
        assert_eq!(
            first(&on_later.timeline, Shown::TooLate),
            asked_later + WINDOW,
            "{:?}",
            on_later.timeline
        );
        assert_eq!(on_later.timeline[20], Shown::TooLate);

        // One route file reaches the right answer on both.
        let text = question_route(&image, "");
        let route = scratch.file("question.route", text.as_bytes());
        let route = ["--route", route.to_str().unwrap()];
        let mut answered = Vec::new();
        for (name, machine, asked) in [
            ("soon", &soon[..], asked_soon),
            ("later", &later[..], asked_later),
        ] {
            let script = scratch.0.join(format!("{name}.script"));
            let state = scratch.0.join(format!("{name}.state"));
            // Before the press, in the route's second segment.
            let planned = format!("{}={}", asked + 3, state.display());
            let extra = [
                &route[..],
                machine,
                &["--route-script-out", script.to_str().unwrap()],
                &["--state-out", &planned, "--picture-stats"],
            ]
            .concat();
            let played = play(&scratch, &format!("route-{name}"), &rom, 40, &extra);
            let report = &played.report;
            assert!(played.output.status.success(), "{name}: {report}");
            let stderr = String::from_utf8_lossy(&played.output.stderr);
            assert!(!stderr.contains("--route"), "{name}: {stderr}");
            // The question shows where it did under the fixed script, the
            // wait is over after its second request, and the route ends
            // six requests into its second segment.
            let timeline = &played.timeline;
            assert_eq!(
                first(timeline, Shown::Question),
                asked,
                "{name}: {timeline:?}"
            );
            let requests = asked + 2 + 6;
            assert_eq!(timeline.len() as u32, requests, "{name}: {timeline:?}");
            assert_eq!(report["requested_fields"], 40, "{name}");
            // A is held from the second segment's field 1, and the guest
            // shows the answer on that request or the next.
            let pressed = asked + 3;
            let right = first(timeline, Shown::Right);
            assert!(
                (pressed..=pressed + 1).contains(&right),
                "{name}: {timeline:?}"
            );
            assert!(
                timeline[right as usize..]
                    .iter()
                    .all(|&shown| shown == Shown::Right)
            );
            assert_eq!(
                report["input"],
                serde_json::json!({"source": "route", "route_sha256": sha256_hex(text.as_bytes())}),
                "{name}"
            );
            let resolved = std::fs::read(&script).unwrap();
            assert_eq!(
                String::from_utf8(resolved.clone()).unwrap(),
                format!(
                    "program {}\nstart boot\n0 0x0000 0 0\n{pressed} 0x8000 0 0\n{} 0x0000 0 0\nend {requests}\n",
                    sha256_hex(&image),
                    pressed + 2
                ),
                "{name}"
            );
            assert_eq!(
                report["route"],
                serde_json::json!({
                    "sha256": sha256_hex(text.as_bytes()),
                    "grid": "32x24",
                    "status": "completed",
                    "actions": [
                        matched(report, "counting", "mark", 0, 0),
                        matched(report, "asked", "mark", 2, asked),
                        matched(report, "question", "wait", 3, asked),
                        matched(report, "answered", "mark", asked + 2, right),
                    ],
                    "script_out": {
                        "requests": requests,
                        "written": true,
                        "sha256": sha256_hex(&resolved),
                    },
                }),
                "{name}"
            );
            assert_eq!(report["states"][0]["status"], "written", "{name}");
            assert!(fields(report)[0]["picture"]["luma"].is_u64(), "{name}");

            // The resolved script repeats the run exactly on its machine.
            let count = requests.to_string();
            let replay = [
                &["--fields", &count, "--render", "--picture-stats"][..],
                &["--input", script.to_str().unwrap()],
                machine,
            ]
            .concat();
            if name == "soon" {
                let (output, replayed) = run_json(&rom, &replay);
                assert!(output.status.success(), "{replayed}");
                assert_eq!(fields(&replayed), fields(report));
                assert_eq!(replayed["state_digest"], report["state_digest"]);
                assert!(replayed.get("route").is_none(), "{replayed}");
            }
            // A state written under the route goes on with that script.
            let resume = [&replay[..], &["--state", state.to_str().unwrap()]].concat();
            let (output, resumed) = run_json(&rom, &resume);
            assert!(output.status.success(), "{name}: {resumed}");
            assert_eq!(resumed["state"]["before_request"], asked + 3, "{name}");
            // The first picture of a process has none before it.
            assert_eq!(
                fields(&resumed)[1..],
                fields(report)[asked as usize + 4..],
                "{name}"
            );
            assert_eq!(resumed["state_digest"], report["state_digest"], "{name}");
            let wait = &report["route"]["actions"][2];
            assert_eq!(wait["name"], "question", "{name}");
            answered.push((
                wait["request"].as_u64().unwrap(),
                right,
                wait["ticks"].as_u64().unwrap(),
            ));
        }
        // The one route's wait matched eight requests later on the later
        // machine, the difference in the fields the two count, and so did
        // the answer. The action's guest time differs with it.
        let [
            (soon_asked, soon_right, soon_ticks),
            (later_asked, later_right, later_ticks),
        ] = answered[..]
        else {
            panic!("two machines");
        };
        assert_eq!(later_asked - soon_asked, u64::from(LATE_BY));
        assert_eq!(later_right - soon_right, LATE_BY);
        assert!(later_ticks > soon_ticks);
    }

    #[test]
    fn a_wait_that_never_matches_stops_the_run() {
        let scratch = Scratch::new("route-timed-out");
        let image = question_image();
        let rom = scratch.file("question.z64", &image);
        // The guest never shows a flat grey. The closest it comes in the
        // five compared requests is the black it starts with.
        let grey = flat(0x60);
        let text = format!(
            "pinch64-route 1\nprogram {}\n\
             1 0x4000 0 0\n\
             1 wait grey picture {grey} {INSIDE} tol 20.00 hold 2 max 3\n\
             0 0x8000 0 0\n\
             0 mark later picture {grey} tol 1.00 max 9\n\
             end 30\n",
            sha256_hex(&image)
        );
        let route = scratch.file("grey.route", text.as_bytes());
        let script = scratch.0.join("grey.script");
        let extra = [
            "--route",
            route.to_str().unwrap(),
            "--route-script-out",
            script.to_str().unwrap(),
            "--input-digest",
        ];
        let played = play(&scratch, "shots", &rom, 40, &extra);
        let report = &played.report;
        assert_eq!(played.output.status.code(), Some(1), "{report}");
        // Armed at request 1 and compared for requests 1, 2 and 3: the
        // run stops there, and the second segment's A is never held.
        assert_eq!(played.timeline, [Shown::Counting; 4]);
        let resolved = std::fs::read(&script).unwrap();
        assert_eq!(
            String::from_utf8(resolved.clone()).unwrap(),
            format!(
                "program {}\nstart boot\n0 0x0000 0 0\n1 0x4000 0 0\nend 4\n",
                sha256_hex(&image)
            )
        );
        assert_eq!(
            report["route"],
            serde_json::json!({
                "sha256": sha256_hex(text.as_bytes()),
                "grid": "32x24",
                "status": "wait_timed_out",
                "actions": [{
                    "name": "grey",
                    "kind": "wait",
                    "status": "timed_out",
                    "armed_request": 1,
                    // Black inside the border is 0x60 from the grey.
                    "best": {"request": 1, "distance": 0x60 * 100},
                }, {
                    "name": "later",
                    "kind": "mark",
                    "status": "not_armed",
                    "armed_request": null,
                    "best": null,
                }],
                "script_out": {
                    "requests": 4,
                    "written": true,
                    "sha256": sha256_hex(&resolved),
                },
            })
        );
        let stderr = String::from_utf8_lossy(&played.output.stderr);
        assert!(
            stderr.contains(
                "--route: wait_timed_out: wait grey was armed at request 1 and not matched within 3 requests"
            ),
            "{stderr}"
        );
        // The same four requests under the resolved script.
        let replay = [
            "--fields",
            "4",
            "--render",
            "--input-digest",
            "--input",
            script.to_str().unwrap(),
        ];
        let (output, replayed) = run_json(&rom, &replay);
        assert!(output.status.success(), "{replayed}");
        assert_eq!(replayed["input_sha256"], report["input_sha256"]);
        assert_eq!(fields(&replayed), fields(report));
        assert_eq!(replayed["state_digest"], report["state_digest"]);

        // Fewer --fields than the route needs: the wait is still armed.
        let played = play(&scratch, "short", &rom, 3, &extra[..2]);
        let report = &played.report;
        assert_eq!(played.output.status.code(), Some(1), "{report}");
        assert_eq!(played.timeline, [Shown::Counting; 3]);
        assert_eq!(report["route"]["status"], "budget_exhausted");
        assert_eq!(report["route"]["actions"][0]["status"], "pending");
        assert_eq!(report["route"]["actions"][0]["armed_request"], 1);
        assert_eq!(report["route"]["actions"][1]["status"], "not_armed");
        let stderr = String::from_utf8_lossy(&played.output.stderr);
        assert!(
            stderr.contains(
                "--route: budget_exhausted: the requests of --fields ended before the route's end"
            ),
            "{stderr}"
        );
    }

    #[test]
    fn a_missed_mark_fails_a_route_that_runs_to_its_end() {
        let scratch = Scratch::new("route-missed");
        let image = question_image();
        let rom = scratch.file("question.z64", &image);
        // The answer's picture is green only in its upper half, and the
        // question does not show for seven requests in a row.
        let marks = format!(
            "0 mark whole picture {} tol 1.00 max 6\n\
             0 mark long picture {} {INSIDE} tol 1.00 hold 7 max 20\n",
            flat(GREEN_LUMA),
            flat(WHITE_LUMA)
        );
        let text = question_route(&image, &marks);
        let route = scratch.file("marks.route", text.as_bytes());
        let dir = scratch.0.join("shots");
        std::fs::create_dir(&dir).unwrap();
        let arguments = [
            "--fields",
            "40",
            "--render",
            "--route",
            route.to_str().unwrap(),
            "--shots",
            dir.to_str().unwrap(),
            "--shot-fields",
            "every:1",
        ];
        let (output, text_report) = run_text(&rom, &arguments);
        assert_eq!(output.status.code(), Some(1), "{text_report}");
        // The whole route ran: the question, and six requests after the
        // wait, which end with the right answer.
        let field_lines = text_report
            .lines()
            .filter(|line| line.starts_with("Field "))
            .count();
        let timeline = shown(&dir, field_lines);
        let asked = first(&timeline, Shown::Question);
        let right = first(&timeline, Shown::Right);
        assert_eq!(timeline.len() as u32, asked + 2 + 6, "{timeline:?}");
        assert_eq!(timeline.last(), Some(&Shown::Right));
        let field_ticks = |request: u32| -> String {
            let line = text_report
                .lines()
                .find(|line| line.starts_with(&format!("Field {} ", request + 1)))
                .unwrap();
            line.split(' ').nth(4).unwrap().to_owned()
        };
        let lines: Vec<_> = text_report
            .lines()
            .filter(|line| line.starts_with("Route") || line.starts_with("Action"))
            .collect();
        let whole = lines[5]
            .strip_prefix(&format!(
                "Action whole mark missed armed {} best request {right} distance ",
                asked + 2
            ))
            .unwrap_or_else(|| panic!("{}", lines[5]));
        // Green against blue in the lower half: a mean far from 1.00.
        assert!(whole.parse::<u32>().unwrap() > 5000, "{whole}");
        assert_eq!(
            [&lines[..5], &lines[6..]].concat(),
            [
                format!(
                    "Route mark_missed grid 32x24 SHA-256 {}",
                    sha256_hex(text.as_bytes())
                ),
                format!(
                    "Action counting mark request 0 ticks {} distance 0",
                    field_ticks(0)
                ),
                format!(
                    "Action asked mark request {asked} ticks {} distance 0",
                    field_ticks(asked)
                ),
                format!(
                    "Action question wait request {asked} ticks {} distance 0",
                    field_ticks(asked)
                ),
                format!(
                    "Action answered mark request {right} ticks {} distance 0",
                    field_ticks(right)
                ),
                format!(
                    "Action long mark missed armed {} best request {} distance 0",
                    asked + 2,
                    asked + 2
                ),
            ],
            "{text_report}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        for problem in [
            format!(
                "--route: mark_missed: mark whole was armed at request {} and not matched within 6 requests",
                asked + 2
            ),
            format!(
                "--route: mark_missed: mark long was armed at request {} and not matched before the route's end",
                asked + 2
            ),
        ] {
            assert!(stderr.contains(&problem), "{stderr}");
        }
    }
}
