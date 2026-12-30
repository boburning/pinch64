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
            "line 4: expected `FIELD wait NAME picture SIG [region X0,Y0,X1,Y1] tol T [hold K] [loop L] max N`".into(),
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
        // What the shared script parser refuses, at the route's line.
        (
            small_route(&image, &format!("0 {DOOR}\n# press\n2 0x8000 0\nend 3\n")).into(),
            "line 6: expected a script line (`FIELD 0xBUTTONS X Y`".into(),
        ),
        // A loop from the wait's own field.
        (
            small_route(
                &image,
                "2 wait door picture 2x1:6464 tol 0.50 loop 2 max 9\nend 3\n",
            )
            .into(),
            "line 4: expected `loop` as a field of the segment before the wait's field 2".into(),
        ),
        // `count reads` after another line of its segment, with another
        // word, and with controller 1 unplugged while its reads count.
        (
            small_route(&image, &format!("0 0x8000 0 0\ncount reads\n1 {DOOR}\nend 3\n")).into(),
            "line 5: `count reads` comes before the other lines of its segment".into(),
        ),
        (
            small_route(&image, &format!("count reads twice\n0 {DOOR}\nend 3\n")).into(),
            "line 4: expected `count reads` alone, as the first line of its segment".into(),
        ),
        (
            small_route(&image, &format!("0 {DOOR}\ncount reads\n2 none\nend 3\n")).into(),
            "line 6: controller 1 stays plugged in while a segment counts its reads".into(),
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
fn a_refused_route_is_named_by_its_line_and_never_repeated() {
    let scratch = Scratch::new("route-private");
    let image = green_image();
    let rom = scratch.file("green.z64", &image);
    // A picture whose cells are in no message of this command.
    let cells = "5a3c".repeat(32 * 24 / 2);
    let picture = format!("32x24:{cells}");
    let program = sha256_hex(&image);
    let head = format!("pinch64-route 1\nprogram {program}\n");
    let good = format!("wait question picture {picture} tol 1.00 max 40");
    let cases = [
        // The kind misspelt: the line is then read as a script's.
        (
            format!("3 Wait question picture {picture} tol 1.00 max 40\nend 9\n"),
            3,
        ),
        (
            format!("3 wait: question picture {picture} tol 1.00 max 40\nend 9\n"),
            3,
        ),
        (
            format!("3\twait_ question picture {picture} tol 1.00 max 40\r\nend 9\r\n"),
            3,
        ),
        // Parts missing, misplaced or wrong.
        (
            format!("3 wait question {picture} tol 1.00 max 40\nend 9\n"),
            3,
        ),
        (
            format!("3 wait question picture {picture} tol 1.0 max 40\nend 9\n"),
            3,
        ),
        (
            format!("3 wait question picture {picture} region {cells} tol 1.00 max 40\nend 9\n"),
            3,
        ),
        (
            format!("3 wait question picture {picture} tol 1.00 loop 3 max 40\nend 9\n"),
            3,
        ),
        (
            format!("3 mark question picture {picture} tol 1.00 loop 1 max 40\nend 9\n"),
            3,
        ),
        (
            format!("3 wait question picture {picture}5a tol 1.00 max 40\nend 9\n"),
            3,
        ),
        (
            format!("3 wait question picture 16x48:{cells} tol 1.00 max 40\nend 9\n"),
            3,
        ),
        (
            format!("3 wait question picture {cells} tol 1.00 max 40\nend 9\n"),
            3,
        ),
        (format!("{picture} {good}\nend 9\n"), 3),
        (format!("3 0x{cells} 0 0\nend 9\n"), 3),
        // Right alone and wrong where they stand.
        (format!("grid 16x48\n3 {good}\nend 9\n"), 4),
        (format!("3 {good}\n3 {good}\nend 9\n"), 4),
        (format!("5 0x8000 0 0\n3 {good}\nend 9\n"), 4),
        (format!("3 {good}\nend 9\n3 {good}\n"), 5),
        (format!("3 {good}\ngrid {picture}\nend 9\n"), 4),
        // `count reads` with another word, and controller 1 unplugged.
        (format!("count reads {picture}\n3 {good}\nend 9\n"), 3),
        (
            format!("3 {good}\ncount reads\n1 none # {cells}\nend 9\n"),
            5,
        ),
    ];
    for (lines, number) in cases {
        let file = scratch.file("private.route", format!("{head}{lines}").as_bytes());
        let arguments = [
            "--fields",
            "20",
            "--render",
            "--route",
            file.to_str().unwrap(),
        ];
        let (output, json) = run_json(&rom, &arguments);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(1), "{lines}: {stderr}");
        assert_eq!(json["stage"], "input", "{lines}: {stdout}");
        assert!(
            stderr.contains(&format!(": line {number}: ")),
            "{lines}: {stderr}"
        );
        for said in [&stderr, &stdout] {
            assert!(
                !said.contains("5a3c5a") && !said.contains("3c5a3c"),
                "{lines}: {said}"
            );
        }
    }
    let text = run_text_refusal(
        &rom,
        &scratch,
        &format!("{head}3 Wait question picture {picture} tol 1.00 max 40\nend 9\n"),
    );
    assert!(!text.contains("5a3c5a"), "{text}");
}

/// What `cartridge run` in text mode writes, to both streams, for a route
/// of `text` that it refuses.
fn run_text_refusal(rom: &Path, scratch: &Scratch, text: &str) -> String {
    let file = scratch.file("text.route", text.as_bytes());
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "20",
        "--render",
        "--route",
        file.to_str().unwrap(),
        rom.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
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
    let cheats = scratch.file("press.cht", b"D0000000 0000\n");
    let cheats = cheats.to_str().unwrap();
    let requires = "required arguments were not provided";
    let conflict = "cannot be used with";
    for (arguments, usage) in [
        // Without --render no request has a picture.
        (&["--route", route][..], requires),
        (&["--render", "--route", route, "--input", other], conflict),
        (
            &["--render", "--route", route, "--poll-input", other],
            conflict,
        ),
        (&["--render", "--route", route, "--movie", other], conflict),
        (
            &["--render", "--route", route, "--movie-out", new],
            conflict,
        ),
        (
            &["--render", "--route", route, "--verify-trace", other],
            conflict,
        ),
        (
            &["--render", "--route", route, "--roundtrip-after", "1"],
            conflict,
        ),
        // A state file does not say where in a route it was taken.
        (&["--render", "--route", route, "--state", other], conflict),
        // One rule ends a run.
        (
            &["--render", "--route", route, "--until-memory", "0x400:00"],
            conflict,
        ),
        (
            &[
                "--render",
                "--route",
                route,
                "--is-viewer",
                "--until-output",
                "x",
            ],
            conflict,
        ),
        // What acts before a request named by its number, which a wait
        // moves.
        (
            &["--render", "--route", route, "--pak-change", "1:1=rumble"],
            conflict,
        ),
        (
            &[
                "--render",
                "--route",
                route,
                "--disk-drive-ipl",
                other,
                "--disk-change",
                "1:none",
            ],
            conflict,
        ),
        (
            &[
                "--render",
                "--route",
                route,
                "--voice-unit",
                "4",
                "--say",
                "1=none",
            ],
            conflict,
        ),
        (
            &[
                "--render",
                "--route",
                route,
                "--cheats",
                cheats,
                "--gameshark-press",
                "1",
            ],
            conflict,
        ),
        // A resolved script is of a route.
        (&["--render", "--route-script-out", new], requires),
        (
            &["--render", "--input", other, "--route-script-out", new],
            conflict,
        ),
        (
            &[
                "--render",
                "--pak-change",
                "1:1=rumble",
                "--route-script-out",
                new,
            ],
            conflict,
        ),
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
        assert!(stderr.contains(usage), "{arguments:?}: {stderr}");
        assert!(stderr.contains("--route"), "{arguments:?}: {stderr}");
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
        question_image_polling(1)
    }

    /// That guest, polling the controllers `polls` times in each field. It
    /// takes the A button from the last poll, and with no poll in a field
    /// from the one before it starts the VI.
    fn question_image_polling(polls: usize) -> Vec<u8> {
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
        lines.extend(poll_four_ports().repeat(polls).into_iter().map(Word));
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

    /// The report of an action that was armed at `armed` and matched
    /// pictures exactly from `request`, for `hold` requests.
    fn matched(
        report: &Value,
        name: &str,
        kind: &str,
        armed: u32,
        request: u32,
        hold: u32,
    ) -> Value {
        serde_json::json!({
            "name": name,
            "kind": kind,
            "status": "matched",
            "armed_request": armed,
            "request": request,
            "ticks": ticks(report, request),
            "distance": 0,
            "last_request": request + hold - 1,
            "best": {"request": request, "distance": 0},
        })
    }

    /// Run `rom` under the script `script` for `requests` requests with
    /// `machine`'s options, and expect the fields, the delivered input
    /// and the final state of the route run that reported `report`.
    fn replays(rom: &Path, script: &Path, requests: u32, machine: &[&str], report: &Value) {
        let count = requests.to_string();
        let replay = [
            &["--fields", &count, "--render", "--input-digest"][..],
            &["--input", script.to_str().unwrap()],
            machine,
        ]
        .concat();
        let (output, replayed) = run_json(rom, &replay);
        assert!(output.status.success(), "{replayed}");
        assert_eq!(fields(&replayed), fields(report));
        assert_eq!(replayed["input_sha256"], report["input_sha256"]);
        assert!(replayed["input_sha256"].is_string(), "{replayed}");
        assert_eq!(replayed["state_digest"], report["state_digest"]);
        assert!(replayed.get("route").is_none(), "{replayed}");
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
                    "timing": exact_timing(),
                    "grid": "32x24",
                    "status": "completed",
                    "actions": [
                        matched(report, "counting", "mark", 0, 0, 1),
                        matched(report, "asked", "mark", 2, asked, 3),
                        matched(report, "question", "wait", 3, asked, 2),
                        matched(report, "answered", "mark", asked + 2, right, 1),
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
            let (output, replayed) = run_json(&rom, &replay);
            assert!(output.status.success(), "{name}: {replayed}");
            assert_eq!(fields(&replayed), fields(report), "{name}");
            assert_eq!(replayed["state_digest"], report["state_digest"], "{name}");
            assert!(replayed.get("route").is_none(), "{name}: {replayed}");
            assert!(replayed.get("script_timing").unwrap().is_null());
            // A state written under the route goes on with that script.
            // Supply the documented extract of the actual route report.
            let timing = serde_json::json!({
                "timing": report["timing"],
                "script_out": report["route"]["script_out"]
            });
            let file = scratch.file(&format!("{name}.timing"), timing.to_string().as_bytes());
            let resume = [
                &replay[..],
                &[
                    "--state",
                    state.to_str().unwrap(),
                    "--input-timing",
                    file.to_str().unwrap(),
                ],
            ]
            .concat();
            let (output, resumed) = run_json(&rom, &resume);
            assert!(output.status.success(), "{name}: {resumed}");
            assert_eq!(resumed["state"]["before_request"], asked + 3, "{name}");
            assert_eq!(
                resumed["script_timing"],
                serde_json::json!({
                    "recorded": exact_timing(), "requested_match": true, "effective_match": true
                })
            );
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
    fn route_frames_counts_the_flip_that_answers_the_question() {
        let scratch = Scratch::new("route-frames");
        let image = question_image();
        let rom = scratch.file("question.z64", &image);
        let route = scratch.file("question.route", question_route(&image, "").as_bytes());
        let played = play(
            &scratch,
            "shots",
            &rom,
            40,
            &["--route", route.to_str().unwrap(), "--vi-memory", "1"],
        );
        assert!(played.output.status.success(), "{}", played.report);
        // The guest switches from QUESTION to RIGHT. Locate both by the
        // actual PPM pixels, independently of action requests and digests.
        let start = first(&played.timeline, Shown::Question);
        let end = first(&played.timeline, Shown::Right);
        assert!(end > start + 1);
        assert!(
            played.timeline[start as usize..end as usize]
                .iter()
                .all(|&picture| picture == Shown::Question)
        );
        let elapsed = ticks(&played.report, end) - ticks(&played.report, start);
        let report = scratch.file("run.json", &played.output.stdout);
        let Some((status, printed)) = route_tool(
            "route_frames.py",
            &["--start", "question", "--end", "answered"],
            &[&report],
        ) else {
            return;
        };
        assert_eq!(status, 0, "{printed}");
        let count: Value = serde_json::from_str(&printed).unwrap();
        assert_eq!(count["guest_ticks"], elapsed);
        assert_eq!(count["fields"], end - start);
        assert_eq!(count["flips"], 1);
        assert_eq!(count["frames"], 1);
    }

    // The gamma dither control. Its guest sets VI gamma dither and shows
    // five 640-pixel-wide buffers in turn, four fields each, of which the VI
    // samples only the left 320 columns: black, white, white again, white
    // with red in a column the VI never samples, and white with a green
    // block in the middle of what it does sample. The second and third
    // flips show the same picture again, so between the first white field
    // and the first with green there are three flips and one frame.
    const DITHER_BLACK: u32 = FB;
    const DITHER_FIRST: u32 = FB + 0x8_0000;
    const DITHER_SAME: u32 = FB + 0x10_0000;
    const DITHER_PADDING: u32 = FB + 0x18_0000;
    const DITHER_CHANGED: u32 = FB + 0x20_0000;
    /// The source rows of both blocks: far from the first and last rows the
    /// VI samples, which its filters reach past.
    const BLOCK_ROWS: std::ops::Range<u32> = 20..200;
    /// The sampled columns that change, far from the window's blanked edges.
    const CHANGED_COLUMNS: std::ops::Range<u32> = 100..200;
    /// The columns that differ in the padding alone: 180 past the last
    /// sampled column, 319.
    const PADDING_COLUMNS: std::ops::Range<u32> = 500..501;
    /// VI_CTRL: pixel advance 3, antialiasing off (replicate), gamma dither
    /// (bit 2), 16-bit type.
    const DITHER_CONTROL: u32 = 0x3306;

    /// Store `colour` in `rows` of `columns` of the 640-pixel-wide picture
    /// at physical `buffer`, uncached.
    fn fill_block(
        buffer: u32,
        rows: std::ops::Range<u32>,
        columns: std::ops::Range<u32>,
        colour: u16,
    ) -> Vec<u32> {
        let at = |row: u32| 0xa000_0000 | (buffer + 2 * (row * WIDTH + columns.start));
        let (from, to) = (at(rows.start), at(rows.end));
        vec![
            0x3c09_0000 | from >> 16, // t1 = the block's first pixel
            0x3529_0000 | from & 0xffff,
            0x3c0a_0000 | to >> 16, // t2 = the pixel below its last row
            0x354a_0000 | to & 0xffff,
            0x340b_0000 | u32::from(colour), // t3 = one pixel
            0x0120_6025,                     // row: t4 = t1
            0x252d_0000 | (2 * (columns.end - columns.start)), // t5 = t1 + one row of the block
            0xa58b_0000,                     // pixel: sh t3, 0(t4)
            0x258c_0002,                     // addiu t4, t4, 2
            0x158d_fffd,                     // bne t4, t5, pixel
            0,
            0x2529_0000 | (2 * WIDTH), // addiu t1, t1, one stride
            0x152a_fff8,               // bne t1, t2, row
            0,
        ]
    }

    /// The guest of the gamma dither control, described above. It counts
    /// fields as the question guest does, by the wraps of VI_V_CURRENT, and
    /// points VI_ORIGIN at the picture of the step, four fields a step.
    fn dither_image() -> Vec<u8> {
        use Asm::{Branch, Label, Word};
        let mut code = Vec::new();
        code.extend(fill(DITHER_BLACK, DITHER_BLACK + PICTURE, 0x0001));
        for buffer in [DITHER_FIRST, DITHER_SAME, DITHER_PADDING, DITHER_CHANGED] {
            code.extend(fill(buffer, buffer + PICTURE, 0xffff));
        }
        code.extend(fill_block(DITHER_PADDING, BLOCK_ROWS, PADDING_COLUMNS, RED));
        code.extend(fill_block(
            DITHER_CHANGED,
            BLOCK_ROWS,
            CHANGED_COLUMNS,
            GREEN,
        ));
        code.push(0x3c08_a440); // lui t0, VI
        for (offset, value) in [
            (0x04, DITHER_BLACK),
            (0x08, WIDTH),
            (0x14, 0x03e5_2239),
            (0x18, 0x0000_020d),
            (0x1c, 0x0000_0c15),
            (0x20, 0x0c15_0c15),
            // 320 pixels from the left edge of the canvas, one source
            // pixel each: half of each 640-pixel row.
            (0x24, 0x006c_01ac),
            (0x28, 0x0025_01ff),
            (0x2c, 0x000e_0204),
            (0x30, 0x400),
            (0x34, 0x400),
            (0x00, DITHER_CONTROL),
        ] {
            code.extend(store(offset, value));
        }
        code.push(0x0000_8025); // s0 = 0: the fields counted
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
            Word(0x2610_0001),           // s0 += 1
            Word(0x0010_6882),           // t5 = s0 >> 2: the step
            Word(0x2dae_0005),           // t6 = t5 < 5
            Branch(0x15c0_0000, "show"), // bne t6, zero
            Word(0),
            Word(0x340d_0005), // t5 = 5: the last step stays
            Label("show"),
            Word(0x000d_6880),            // t5 <<= 2
            Word(0x3c0c_a000),            // t4 = uncached RDRAM
            Word(0x018d_6021),            // t4 += t5
            Word(0x8d99_0000 | RDP_LIST), // t9 = the step's picture
            Word(0xad19_0004),            // VI_ORIGIN = t9
            Branch(0x1000_0000, "field"), // beq zero, zero
            Word(0),
        ]);
        // Black for two steps, so that it shows before white does.
        let steps = [
            DITHER_BLACK,
            DITHER_BLACK,
            DITHER_FIRST,
            DITHER_SAME,
            DITHER_PADDING,
            DITHER_CHANGED,
        ];
        image(&assemble(lines), &steps)
    }

    /// Two marks and no input: the first white picture and the first with
    /// the green block, each in cells that the picture fills.
    fn dither_route(rom: &[u8]) -> String {
        let (white, green) = (flat(WHITE_LUMA), flat(GREEN_LUMA));
        format!(
            "pinch64-route 1\n\
             program {}\n\
             0 mark shown picture {white} region 1,1,15,23 tol 1.00 max 30\n\
             0 mark changed picture {green} region 5,3,10,19 tol 1.00 max 40\n\
             end 30\n",
            sha256_hex(rom)
        )
    }

    /// One run of the dither guest: its report, and each request's VI
    /// origin from the probe and its picture from the `--shots` file.
    struct Dithered {
        output: Output,
        report: Value,
        origins: Vec<u32>,
        pictures: Vec<Vec<u8>>,
    }

    impl Dithered {
        fn digest(&self, request: usize) -> &str {
            fields(&self.report)[request]["scanout"]["rgb_sha256"]
                .as_str()
                .unwrap()
        }

        /// The digest of the buffer's bytes at `request`, sampled or not.
        fn probe(&self, request: usize) -> &str {
            fields(&self.report)[request]["vi_memory"]["sha256"]
                .as_str()
                .unwrap()
        }

        /// The first request that shows the picture at `origin`.
        fn first(&self, origin: u32) -> usize {
            self.origins
                .iter()
                .position(|&shown| shown == origin)
                .unwrap_or_else(|| panic!("no {origin:#x} in {:x?}", self.origins))
        }

        /// The requests that show the picture at `origin`.
        fn showing(&self, origin: u32) -> Vec<usize> {
            (0..self.origins.len())
                .filter(|&request| self.origins[request] == origin)
                .collect()
        }
    }

    /// Run the dither guest's `rom` with `arguments`, writing every picture
    /// to a new directory `name`, and check each against what its buffer
    /// holds in the sampled columns. `noise` is the most a channel may be
    /// above the 5-bit colour widened to eight bits: 1 under gamma dither
    /// (`gamma_dither_adds_noise_within_its_bounds` in pinch64-rdp), 0
    /// without it.
    fn play_dithered(
        scratch: &Scratch,
        name: &str,
        rom: &Path,
        arguments: &[&str],
        noise: u8,
    ) -> Dithered {
        let dir = scratch.0.join(name);
        std::fs::create_dir(&dir).unwrap();
        let common = [
            "--fields",
            "40",
            "--render",
            // 240 rows of the 640-pixel stride: every byte of a buffer's
            // picture, the unsampled columns included.
            "--vi-memory",
            "307200",
            "--shots",
            dir.to_str().unwrap(),
            "--shot-fields",
            "every:1",
        ];
        let (output, report) = run_json(rom, &[&common[..], arguments].concat());
        let mut origins = Vec::new();
        let mut pictures = Vec::new();
        for (request, field) in fields(&report).iter().enumerate() {
            assert_eq!(field["outcome"], "field", "request {request}");
            let probe = &field["vi_memory"];
            assert_eq!(
                probe["registers"][0],
                format!("{DITHER_CONTROL:#010X}"),
                "request {request}: the guest's VI_CTRL keeps its dither bit"
            );
            let origin = probe["physical"].as_str().unwrap();
            let origin = u32::from_str_radix(origin.strip_prefix("0x").unwrap(), 16).unwrap();
            let file = dir.join(format!("field-{request:06}.ppm"));
            let bytes = std::fs::read(&file).unwrap_or_else(|error| panic!("{file:?}: {error}"));
            let (width, height, rgb) = ppm(&bytes);
            assert_eq!((width, height), (WIDTH, HEIGHT), "request {request}");
            let near = |x: u32, y: u32, colour: [u8; 3]| {
                let at = 3 * (y * width + x) as usize;
                let pixel = &rgb[at..at + 3];
                assert!(
                    (0..3).all(|c| (colour[c]..=colour[c] + noise).contains(&pixel[c])),
                    "request {request} at {origin:#x}: ({x}, {y}) is {pixel:?}, not {colour:?}"
                );
            };
            // Left of the block, in it, and past the window, on a line
            // that crosses both blocks.
            const WHITE: [u8; 3] = [248; 3];
            let (ground, block) = match origin {
                DITHER_BLACK => ([0; 3], [0; 3]),
                DITHER_FIRST | DITHER_SAME | DITHER_PADDING => (WHITE, WHITE),
                DITHER_CHANGED => (WHITE, [0, 248, 0]),
                other => panic!("request {request} shows {other:#x}"),
            };
            near(50, 100, ground);
            near(150, 100, block);
            near(250, 100, ground);
            // Nothing right of the window is shown, the red column least
            // of all: no pixel of any picture is red.
            let red = rgb
                .as_chunks::<3>()
                .0
                .iter()
                .position(|&[r, g, _]| r > 128 && g < 128);
            assert_eq!(red, None, "request {request} at {origin:#x}");
            assert_eq!(rgb[3 * (100 * width + 500) as usize..][..3], [0; 3]);
            origins.push(origin);
            pictures.push(rgb.to_vec());
        }
        Dithered {
            output,
            report,
            origins,
            pictures,
        }
    }

    #[test]
    fn route_frames_counts_a_dithered_game_only_without_the_noise() {
        let scratch = Scratch::new("route-frames-dither");
        let image = dither_image();
        let rom = scratch.file("dither.z64", &image);
        let route = scratch.file("dither.route", dither_route(&image).as_bytes());
        let route = ["--route", route.to_str().unwrap()];
        let noisy = play_dithered(&scratch, "noisy", &rom, &route, 1);
        assert!(noisy.output.status.success(), "{}", noisy.report);
        let quiet = play_dithered(
            &scratch,
            "quiet",
            &rom,
            &[&route[..], &["--no-vi-gamma-dither"]].concat(),
            0,
        );
        assert!(quiet.output.status.success(), "{}", quiet.report);
        eprintln!("renderer: {}", quiet.report["renderer"]);

        // The option is display only. The guest ran the same on both: the
        // same pictures at the same requests and ticks, the same VI
        // registers and probed bytes, and the same machine at the end.
        assert_eq!(quiet.report["vi_gamma_dither"], false);
        assert!(noisy.report.get("vi_gamma_dither").is_none());
        assert_eq!(quiet.origins, noisy.origins);
        assert_eq!(quiet.report["state_digest"], noisy.report["state_digest"]);
        assert!(quiet.report["state_digest"].is_string());
        let guest = |report: &Value| -> Vec<Value> {
            fields(report)
                .iter()
                .map(|field| {
                    let mut field = field.clone();
                    assert!(field.as_object_mut().unwrap().remove("scanout").is_some());
                    field
                })
                .collect()
        };
        assert_eq!(guest(&quiet.report), guest(&noisy.report));
        assert!(
            fields(&quiet.report)
                .iter()
                .all(|field| field["ticks"].is_u64())
        );

        // What the guest shows, from the origins it was written to show and
        // the pixels checked above: four requests of each white buffer in
        // turn, then the green block.
        let start = quiet.first(DITHER_FIRST);
        let end = quiet.first(DITHER_CHANGED);
        let white = [DITHER_FIRST, DITHER_SAME, DITHER_PADDING];
        let expected: Vec<u32> = white.iter().flat_map(|&origin| [origin; 4]).collect();
        assert_eq!(quiet.origins[start..end], expected);
        assert!(quiet.origins[..start].iter().all(|&o| o == DITHER_BLACK));
        assert!(start > 0);
        // The buffers' own bytes, from the probe: the second holds what the
        // first does, and the third differs from them only where the VI
        // does not sample. A reader that took its pictures from these
        // bytes would count that flip.
        for played in [&quiet, &noisy] {
            let bytes = |origin| played.probe(played.first(origin));
            assert_eq!(bytes(DITHER_FIRST), bytes(DITHER_SAME));
            assert_ne!(bytes(DITHER_SAME), bytes(DITHER_PADDING));
            assert_ne!(bytes(DITHER_PADDING), bytes(DITHER_CHANGED));
        }
        // Both marks matched there on both runs, after they were armed.
        for played in [&quiet, &noisy] {
            let actions = &played.report["route"]["actions"];
            for (action, name, request) in [(0, "shown", start), (1, "changed", end)] {
                let action = &actions[action];
                assert_eq!(action["name"], name);
                assert_eq!(action["status"], "matched", "{action}");
                assert_eq!(action["armed_request"], 0, "{action}");
                assert_eq!(action["request"], request, "{action}");
                assert_eq!(
                    action["ticks"],
                    ticks(&played.report, request as u32),
                    "{action}"
                );
            }
        }
        // Without noise the hand-written signatures are exact.
        assert_eq!(
            quiet.report["route"]["actions"],
            serde_json::json!([
                matched(&quiet.report, "shown", "mark", 0, start as u32, 1),
                matched(&quiet.report, "changed", "mark", 0, end as u32, 1),
            ])
        );

        // The problem: under gamma dither the same visible picture never
        // has the same digest twice, in one buffer or in two, although its
        // pixels are the quiet run's to within the noise.
        let mut digests: Vec<&str> = (start..end).map(|request| noisy.digest(request)).collect();
        assert_ne!(
            noisy.digest(noisy.first(DITHER_FIRST)),
            noisy.digest(noisy.first(DITHER_SAME))
        );
        digests.sort_unstable();
        digests.dedup();
        assert_eq!(digests.len(), end - start, "{digests:?}");
        for request in start..end + 4 {
            let (with, without) = (&noisy.pictures[request], &quiet.pictures[request]);
            assert!(
                with.iter()
                    .zip(without)
                    .all(|(&with, &without)| with == without || with == without + 1),
                "request {request}"
            );
            assert_ne!(with, without, "request {request}: no noise");
        }
        // The fix: without the noise, equal visible pictures are equal
        // pixels and one digest, whichever buffer holds them and whatever
        // its unsampled columns hold. The green block is another.
        let still = quiet.digest(start);
        for &origin in &white {
            for request in quiet.showing(origin) {
                assert_eq!(quiet.digest(request), still, "request {request}");
                assert_eq!(quiet.pictures[request], quiet.pictures[start]);
            }
        }
        let changed = quiet.showing(DITHER_CHANGED);
        assert!(changed.len() >= 4, "{changed:?}");
        for &request in &changed {
            assert_eq!(quiet.digest(request), quiet.digest(end));
        }
        assert_ne!(quiet.digest(end), still);

        // The frame counter reads the quiet report: three flips, of which
        // only the last shows another picture.
        let report = scratch.file("quiet.json", &quiet.output.stdout);
        let options = ["--start", "shown", "--end", "changed"];
        let Some((status, printed, errors)) =
            route_tool_output("route_frames.py", &options, &[&report])
        else {
            return;
        };
        assert_eq!((status, errors.as_str()), (0, ""), "{printed}");
        let count: Value = serde_json::from_str(&printed).unwrap();
        let elapsed = ticks(&quiet.report, end as u32) - ticks(&quiet.report, start as u32);
        assert_eq!(count["guest_ticks"], elapsed);
        assert_eq!(count["fields"], end - start);
        assert_eq!(count["flips"], 3);
        assert_eq!(count["in_place_changes"], 0);
        assert_eq!(count["frames"], 1);
        assert_eq!(count["vi_gamma_dither"], false);
        // And refuses the noisy one, whose digests would make every flip a
        // frame, with the option to record with.
        let report = scratch.file("noisy.json", &noisy.output.stdout);
        let (status, printed, errors) =
            route_tool_output("route_frames.py", &options, &[&report]).unwrap();
        assert_eq!((status, printed.as_str()), (2, ""), "{errors}");
        assert!(
            errors.ends_with(
                "route_frames.py: error: VI gamma dither: record with --no-vi-gamma-dither\n"
            ),
            "{errors}"
        );
    }

    /// The option is no part of a state file: the one a run with it writes
    /// is the one a run without it writes, and each run goes on from the
    /// other's state as from its own. The noise of a run without the option
    /// goes on where the continuation in the state left it.
    #[test]
    fn a_state_file_goes_between_runs_with_and_without_gamma_dither() {
        let scratch = Scratch::new("state-dither");
        let rom = scratch.file("dither.z64", &dither_image());
        let noisy = ["--fields", "22", "--render"];
        let quiet = [&noisy[..], &["--no-vi-gamma-dither"]].concat();
        // Before request 12, among the white pictures.
        let write = |common: &[&str], name: &str| {
            let state = scratch.0.join(name);
            let planned = format!("12={}", state.display());
            let (output, plain) = run_json(&rom, &[common, &["--state-out", &planned]].concat());
            assert!(output.status.success(), "{name}: {plain}");
            assert_eq!(plain["states"][0]["status"], "written", "{name}");
            (plain, state)
        };
        let (noisy_plain, noisy_state) = write(&noisy, "noisy.state");
        let (quiet_plain, quiet_state) = write(&quiet, "quiet.state");
        let digests = |report: &Value| -> Vec<String> {
            fields(report)
                .iter()
                .map(|field| field["scanout"]["rgb_sha256"].as_str().unwrap().to_owned())
                .collect()
        };
        // The pictures after the state differ between the runs, and in the
        // noisy run from each other, so going on is not vacuous.
        let (with, without) = (digests(&noisy_plain), digests(&quiet_plain));
        assert!((12..22).all(|request| with[request] != without[request]));
        let mut later = with[12..].to_vec();
        later.sort_unstable();
        later.dedup();
        assert_eq!(later.len(), 10, "{with:?}");
        later = without[12..].to_vec();
        later.dedup();
        assert!(later.len() > 1, "{without:?}");
        assert_eq!(
            std::fs::read(&noisy_state).unwrap(),
            std::fs::read(&quiet_state).unwrap()
        );
        for (common, state, plain) in [
            (&noisy[..], &quiet_state, &noisy_plain),
            (&quiet[..], &noisy_state, &quiet_plain),
        ] {
            let resume = ["--state", state.to_str().unwrap()];
            let (output, resumed) = run_json(&rom, &[common, &resume].concat());
            assert!(output.status.success(), "{common:?}: {resumed}");
            assert_eq!(resumed["state"]["before_request"], 12, "{common:?}");
            assert_eq!(fields(&resumed), &fields(plain)[12..], "{common:?}");
            assert_eq!(resumed["state_digest"], plain["state_digest"], "{common:?}");
        }
    }

    /// With t0 at VI, wait for one wrap of VI_V_CURRENT.
    const WRAP: [u32; 6] = [
        0x8d09_0010, // t1 = VI_V_CURRENT
        0x0120_5025, // line: t2 = t1
        0x8d09_0010, // t1 = VI_V_CURRENT
        0x012a_582b, // t3 = t1 < t2
        0x1160_fffc, // beq t3, zero, line
        0,
    ];

    #[test]
    fn route_audio_counts_only_the_second_transfer() {
        // Start a silent 512-frame DMA while black. Switch to white four
        // fields later. Two fields after that, transfer 4096 more frames.
        let mut code = fill(QUESTION, QUESTION + PICTURE, 0xffff);
        code.extend(video());
        code.push(0x3c08_a450); // t0 = AI
        for (offset, value) in [(16, 1520), (20, 15), (8, 1), (0, 0x20_0000), (4, 512 * 4)] {
            code.extend(store(offset, value));
        }
        code.push(0x3c08_a440); // t0 = VI
        code.extend(WRAP.repeat(4));
        code.extend(store(4, QUESTION));
        code.extend(WRAP.repeat(2));
        code.push(0x3c08_a450);
        code.extend(store(0, 0x20_0000));
        code.extend(store(4, 4096 * 4));
        code.extend(IDLE);

        let scratch = Scratch::new("route-audio");
        let image = image(&code, &[]);
        let rom = scratch.file("silent.z64", &image);
        let route = format!(
            "pinch64-route 1\nprogram {}\n\
             0 wait white picture {} {INSIDE} tol 1.00 hold 2 max 12\nend 12\n",
            sha256_hex(&image),
            flat(WHITE_LUMA),
        );
        let route = scratch.file("silent.route", route.as_bytes());
        let reports = ["exact.json", "candidate.json", "fast.json"].map(|name| {
            let mut args = vec![
                "--fields",
                "24",
                "--render",
                "--route",
                route.to_str().unwrap(),
            ];
            if name == "fast.json" {
                args.push("--fast");
            }
            let (output, report) = run_json(&rom, &args);
            assert!(output.status.success(), "{report}");
            assert_eq!(report["audio"]["frames"], 512 + 4096);
            scratch.file(name, &output.stdout)
        });
        let Some((status, printed)) = route_tool(
            "route_audio.py",
            &["--align", "white", "--fields", "12"],
            &[&reports[0], &reports[1]],
        ) else {
            return;
        };
        assert_eq!(status, 0, "{printed}");
        let counts: Value = serde_json::from_str(&printed).unwrap();
        assert_eq!(counts["reference_frames"], 4096);
        assert_eq!(counts["candidate_frames"], 4096);
        assert_eq!(counts["timing"], "same");
        let options = ["--align", "white", "--fields", "12"];
        let (status, printed) =
            route_tool("route_audio.py", &options, &[&reports[0], &reports[2]]).unwrap();
        assert_eq!(status, 0, "{printed}");
        let counts: Value = serde_json::from_str(&printed).unwrap();
        assert_eq!(counts["reference_frames"], 4096);
        assert_eq!(counts["candidate_frames"], 4096);
        assert_eq!(counts["timing"], "different");
        let (status, printed, errors) =
            route_tool_output("route_audio.py", &options, &[&reports[2], &reports[0]]).unwrap();
        assert_eq!(status, 2);
        assert!(printed.is_empty());
        assert!(
            errors.contains("reference timing contract is not Exact"),
            "{errors}"
        );
    }

    /// How the save check's runs mount and export the bytes they carry.
    struct Carried<'a> {
        /// Mounts the starting bytes in the play run and both replays.
        start: &'a [&'a str],
        /// The option that mounts a file, and the one that exports to
        /// `prefix` and a new file.
        mount: &'a str,
        export: &'a str,
        prefix: &'a str,
        /// Tells `route_save.py` what is carried.
        tool: &'a [&'a str],
    }

    /// Run the save check's five runs on a guest that shows black, then
    /// white, then changes its save with `change_save` and the data in
    /// `list`: green if the new value in t6 is zero and red otherwise.
    /// `header` declares the save board. `exports` are the bytes each
    /// replay must write. Return the reports and what the tool printed, or
    /// `None` without python3.
    fn route_save_control(
        scratch: &Scratch,
        change_save: Vec<u32>,
        list: &[u32],
        header: Option<&[u8; 4]>,
        carried: &Carried,
        exports: [&[u8]; 2],
    ) -> Option<([PathBuf; 5], i32, String)> {
        let mut code = fill(QUESTION, QUESTION + PICTURE, 0xffff);
        code.extend(fill(RIGHT, RIGHT + PICTURE, GREEN));
        code.extend(fill(TOO_LATE, TOO_LATE + PICTURE, RED));
        code.extend(video());
        code.extend(WRAP.repeat(3));
        code.extend(store(4, QUESTION));
        code.extend(WRAP.repeat(3));
        code.extend(change_save);
        code.extend([
            0x3c08_a440,                  // t0 = VI
            0x11c0_0002,                  // beq t6 (the new value), zero, show
            0x3c09_0000 | RIGHT >> 16,    // t1 = green
            0x3c09_0000 | TOO_LATE >> 16, // t1 = red
            0xad09_0004,                  // show: VI_ORIGIN = t1
        ]);
        code.extend(IDLE);
        let mut image = image(&code, list);
        if let Some(declared) = header {
            image[0x3c..0x40].copy_from_slice(declared);
        }
        let rom = scratch.file("counter.z64", &image);
        let route = |name, marks: String| {
            let text = format!(
                "pinch64-route 1\nprogram {}\n{marks}end 10\n",
                sha256_hex(&image)
            );
            scratch.file(name, text.as_bytes())
        };
        let mark = |name: &str, luma| {
            format!(
                "1 mark {name} picture {} {INSIDE} tol 1.00 hold 2 max 9\n",
                flat(luma)
            )
        };
        let play = route(
            "play.route",
            mark("white", WHITE_LUMA) + &mark("green", GREEN_LUMA),
        );
        let resume = route("resume.route", mark("red", 74)); // 77 * 248 >> 8
        let script = scratch.0.join("play.script");
        let run = |name: &str, fields: &str, args: &[&str], exit| {
            let options = [
                &["--fields", fields, "--render", "--input-digest"][..],
                args,
            ]
            .concat();
            let (output, report) = run_json(&rom, &options);
            assert_eq!(output.status.code(), Some(exit), "{report}");
            (scratch.file(name, &output.stdout), report)
        };
        let (report, played) = run(
            "play.json",
            "12",
            &[
                &[
                    "--route",
                    play.to_str().unwrap(),
                    "--route-script-out",
                    script.to_str().unwrap(),
                ],
                carried.start,
            ]
            .concat(),
            0,
        );
        // Stop on white and green, before their second confirming pictures.
        let capture = |name: &str, action: usize, bytes: &[u8], exit| {
            let onset = played["route"]["actions"][action]["request"].as_u64();
            let fields = (onset.expect("a matched action") + 1).to_string();
            let save = scratch.0.join(format!("{name}.sav"));
            let path = save.to_str().unwrap();
            let out = format!("{}{path}", carried.prefix);
            let (replay, _) = run(
                &format!("{name}.json"),
                &fields,
                &[
                    &["--input", script.to_str().unwrap(), carried.export, &out],
                    carried.start,
                ]
                .concat(),
                0,
            );
            assert!(std::fs::read(path).unwrap() == bytes, "{name}");
            let (cold, _) = run(
                &format!("cold-{name}.json"),
                "12",
                &["--route", resume.to_str().unwrap(), carried.mount, path],
                exit,
            );
            (replay, cold)
        };
        let (before, control) = capture("before", 0, exports[0], 1);
        let (after, reload) = capture("after", 1, exports[1], 0);
        let reports = [report, before, after, control, reload];
        let (status, printed) = route_tool(
            "route_save.py",
            &[
                &["--start", "white", "--end", "green", "--resume", "red"],
                carried.tool,
            ]
            .concat(),
            &reports.each_ref().map(PathBuf::as_path),
        )?;
        Some((reports, status, printed))
    }

    #[test]
    fn route_save_sees_progress_only_after_the_sram_write() {
        // Black, then white, then increment SRAM. An erased board's -1
        // becomes 0 (green). Booting with that 0 gives 1 (red).
        let scratch = Scratch::new("route-save");
        let carried = Carried {
            start: &[],
            mount: "--save",
            export: "--save-out",
            prefix: "",
            tool: &[],
        };
        let Some((_, status, printed)) = route_save_control(
            &scratch,
            count_sram(),
            &[],
            Some(b"EDE\x30"), // 32 KiB SRAM
            &carried,
            [&sram_with(!0), &sram_with(0)],
        ) else {
            return;
        };
        assert_eq!(status, 0, "{printed}");
        assert_eq!(
            serde_json::from_str::<Value>(&printed).unwrap()["verdict"],
            "pass"
        );
    }

    /// Where [`count_pak_frames`] puts its three Joybus frames of 64 bytes.
    const PAK_QUERY: u32 = RDP_LIST;
    const PAK_READ: u32 = RDP_LIST + 64;
    const PAK_WRITE: u32 = RDP_LIST + 128;

    /// For port 1: a status query, so the Pak reports its insertion and
    /// then answers; a read of block 0 (address CRC 0); and a write of 32
    /// zero bytes there.
    fn count_pak_frames() -> Vec<u32> {
        let mut write = [0; 35];
        write[0] = 0x03;
        [
            pak_frame(1, &[0x00], 3),
            pak_frame(1, &[0x02, 0, 0], 33),
            pak_frame(1, &write, 1),
        ]
        .as_flattened()
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_be_bytes)
        .collect()
    }

    /// Add one to the first byte of port 1's Controller Pak and clear the
    /// rest of its first block, with [`count_pak_frames`] at `RDP_LIST`. The
    /// new byte stays in t6.
    fn count_pak() -> Vec<u32> {
        let mut code = joybus_exchange(PAK_QUERY, PAK_REPLIES);
        code.extend(joybus_exchange(PAK_READ, PAK_REPLIES));
        code.extend([
            0x3c0d_a000,                     // t5 = uncached RDRAM
            0x91ae_0000 | (PAK_REPLIES + 5), // lbu t6, the first byte read
            0x25ce_0001,                     // addiu t6, t6, 1
            0x31ce_00ff,                     // andi t6, t6, 0xff
            0xa1ae_0000 | (PAK_WRITE + 5),   // sb t6, the first byte to write
        ]);
        code.extend(joybus_exchange(PAK_WRITE, PAK_REPLIES));
        code
    }

    #[test]
    fn route_save_sees_progress_only_after_the_controller_pak_write() {
        // As the SRAM control, on a cartridge with no save board. A card of
        // 0xff bytes gets 0 in its first block (green). Booting with that
        // card gives 1 (red).
        let scratch = Scratch::new("route-save-pak");
        let start = scratch.file("start.pak", &[0xff; PAK_BYTES]);
        let mut counted = [0xff; PAK_BYTES];
        counted[..32].fill(0);
        let carried = Carried {
            start: &["--controller-pak", start.to_str().unwrap()],
            mount: "--controller-pak",
            export: "--pak-out",
            prefix: "1=",
            tool: &["--pak", "1"],
        };
        let Some((reports, status, printed)) = route_save_control(
            &scratch,
            count_pak(),
            &count_pak_frames(),
            None,
            &carried,
            [&[0xff; PAK_BYTES], &counted],
        ) else {
            return;
        };
        assert_eq!(status, 0, "{printed}");
        assert_eq!(
            serde_json::from_str::<Value>(&printed).unwrap()["verdict"],
            "pass"
        );
        // The cartridge has no save for the reader to fall back on, and the
        // card of another port is not this one.
        let marks = ["--start", "white", "--end", "green", "--resume", "red"];
        let paths = reports.each_ref().map(PathBuf::as_path);
        for (options, refusal) in [
            (&[][..], "invalid cartridge save record\n"),
            (
                &["--pak", "2"][..],
                "need a Controller Pak in the chosen port\n",
            ),
        ] {
            let options = [&marks[..], options].concat();
            let (status, printed, errors) =
                route_tool_output("route_save.py", &options, &paths).unwrap();
            assert_eq!((status, printed.as_str()), (2, ""), "{errors}");
            assert!(errors.ends_with(refusal), "{errors}");
        }
    }

    /// Run a route tool on the reports the headless command printed, and
    /// expect nothing on its standard error.
    fn route_tool(name: &str, options: &[&str], reports: &[&Path]) -> Option<(i32, String)> {
        let (status, printed, errors) = route_tool_output(name, options, reports)?;
        assert!(errors.is_empty(), "{options:?}: {errors}");
        Some((status, printed))
    }

    /// Run a route tool: its exit status, standard output and standard
    /// error, or `None` where there is no python3 to run it with.
    fn route_tool_output(
        name: &str,
        options: &[&str],
        reports: &[&Path],
    ) -> Option<(i32, String, String)> {
        let tool = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/bench")
            .join(name);
        assert!(tool.is_file(), "{}", tool.display());
        let output = Command::new("python3")
            .args(["-I", "-B"])
            .arg(&tool)
            .args(options)
            .args(reports)
            .output();
        let output = match output {
            Ok(output) => output,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                assert!(
                    std::env::var_os("CI").is_none(),
                    "python3 is needed to run tools/bench/{name}"
                );
                eprintln!("SKIPPED: no python3 to run tools/bench/{name} with");
                return None;
            }
            Err(error) => panic!("python3: {error}"),
        };
        let errors = String::from_utf8(output.stderr).unwrap();
        let printed = String::from_utf8(output.stdout).unwrap();
        Some((
            output.status.code().expect("an exit status"),
            printed,
            errors,
        ))
    }

    fn compare(reference: &Path, candidate: &Path, options: &[&str]) -> Option<(i32, String)> {
        route_tool("route_compare.py", options, &[reference, candidate])
    }

    #[test]
    fn a_snap_station_reset_restarts_the_route_clock() {
        let scratch = Scratch::new("route-reset");
        let image = snap_station_image(0x5a);
        let rom = scratch.file("reset.z64", &image);
        let green = flat(GREEN_LUMA);
        let route = format!(
            "pinch64-route 1\nprogram {}\n\
             0 mark before picture {green} {INSIDE} tol 1.00 max 1\n\
             1 mark after picture {green} {INSIDE} tol 1.00 max 2\nend 3\n",
            sha256_hex(&image)
        );
        let route = scratch.file("reset.route", route.as_bytes());
        let args = [
            "--fields",
            "4",
            "--render",
            "--snap-station",
            "--fast",
            "--route",
            route.to_str().unwrap(),
        ];
        let (output, report) = run_json(&rom, &args);
        assert!(output.status.success(), "{report}");
        // The second boot sees the station's new step and skips the
        // Joybus write. Its first green picture therefore takes less time.
        let actions = &report["route"]["actions"];
        assert_eq!(actions[0]["request"], 0);
        assert_eq!(actions[1]["request"], 1);
        assert!(ticks(&report, 1) < ticks(&report, 0));
        let history = report["timing"]["effective"].as_array().unwrap();
        assert_eq!(history.len(), 4);
        for (boundary, (request, event)) in
            history
                .iter()
                .zip([(0, "boot"), (0, "switch"), (1, "reset"), (1, "switch")])
        {
            assert_eq!(boundary["event"], event);
            assert_eq!(boundary["request"], request);
        }
        let path = scratch.file("reset.json", &output.stdout);
        let Some((code, printed)) = compare(&path, &path, &["--json"]) else {
            return;
        };
        // Both clocks are valid. Matching at arming still fails alignment.
        assert_eq!(code, 1, "{printed}");
        let result: Value = serde_json::from_str(&printed).unwrap();
        assert_eq!(result["timing"], "same");
        assert_eq!(
            result["failures"],
            serde_json::json!(["alignment_at_arming"])
        );
    }

    #[test]
    fn the_same_actions_can_match_under_different_timing_profiles() {
        let scratch = Scratch::new("route-timing");
        let image = question_image();
        let rom = scratch.file("question.z64", &image);
        let route = scratch.file("question.route", question_route(&image, "").as_bytes());
        let common = [
            "--fields",
            "40",
            "--render",
            "--route",
            route.to_str().unwrap(),
        ];
        let (plain_out, plain) = run_json(&rom, &common);
        let fast_args = [&common[..], &["--fast"]].concat();
        let (fast_out, fast) = run_json(&rom, &fast_args);
        assert!(plain_out.status.success(), "{plain}");
        assert!(fast_out.status.success(), "{fast}");
        assert_eq!(plain["timing_contract"], "exact");
        assert_eq!(fast["engine"], "fast");
        assert_eq!(fast["timing_contract"], "mixed");
        assert_eq!(plain["route"]["timing"], exact_timing());
        assert_eq!(plain["timing"], plain["route"]["timing"]);
        assert_eq!(fast["timing"], fast["route"]["timing"]);
        assert_eq!(fast["timing"]["requested"], fast_profile());
        // IPL3 runs outside RDRAM first. The payload that draws the
        // pictures is in RDRAM before it even starts the VI.
        let history = fast["timing"]["effective"].as_array().unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0], exact_timing()["effective"][0]);
        assert_eq!(history[1]["event"], "switch");
        assert_eq!(history[1]["profile"], fast_profile());
        assert_eq!(history[1]["request"], 0);
        let handover = history[1]["ticks"].as_u64().unwrap();
        assert!((1..ticks(&fast, 0)).contains(&handover));
        let reference = scratch.file("exact.json", &plain_out.stdout);
        let candidate = scratch.file("fast.json", &fast_out.stdout);
        let options = ["--align", "question", "--window", "0", "--json"];
        let Some((code, printed)) = compare(&reference, &candidate, &options) else {
            return;
        };
        assert_eq!(code, 0, "{printed}");
        let result: Value = serde_json::from_str(&printed).unwrap();
        assert_eq!(result["counts"]["within"], 2);
        assert_eq!(result["timing"], "different");
        assert_eq!(result["timing_requests_differ"], true);
        assert_eq!(result["reference_timing"], plain["timing"]);
        assert_eq!(result["candidate_timing"], fast["timing"]);
        let (output, text) = run_text(&rom, &fast_args);
        assert!(output.status.success(), "{text}");
        assert!(text.contains("Timing mixed, CPU"), "{text}");
        assert!(
            text.contains(&format!("switch at request 0 tick {handover}: fast v2")),
            "{text}"
        );
    }

    /// The comparer's last line: see its README section. `statuses` are
    /// the route statuses of the reference and the candidate. `judged` is
    /// the actions judged and, of those, within, outside, not reached and
    /// missing in the reference. `noted` is what is reported and not
    /// judged: actions left out, actions matched at arming, pairs in
    /// another order and launch settings that differ.
    fn counts(
        verdict: &str,
        statuses: [&str; 2],
        judged: [u32; 5],
        largest: Option<u32>,
        noted: [u32; 4],
        window: u32,
    ) -> String {
        let [reference, candidate] = statuses;
        let [judged, within, outside, not_reached, missing] = judged;
        let [left_out, arming, inversions, setup] = noted;
        let largest = largest.map_or(String::from("none"), |largest| largest.to_string());
        format!(
            "Route comparison {verdict}: reference {reference}, candidate {candidate}, \
             judged {judged}, within {within}, outside {outside}, not reached {not_reached}, \
             reference missing {missing}, not judged {left_out}, largest difference {largest}, \
             matched at arming {arming}, order inversions {inversions}, \
             setup differences {setup}, window {window}, timing same\n"
        )
    }

    #[test]
    fn the_route_comparison_reads_the_reports_of_two_machines() {
        let scratch = Scratch::new("route-compare");
        let image = question_image();
        let rom = scratch.file("question.z64", &image);
        let later = scratch.file("later.cht", LATER.as_bytes());
        let later = ["--cheats", later.to_str().unwrap()];
        // Four actions: `counting`, which shows from request 0 where it
        // is armed, `asked` and the wait `question`, and `answered`.
        let text = question_route(&image, "");
        let route = scratch.file("question.route", text.as_bytes());
        // The same route without `counting`: its first action is `asked`,
        // armed at request 2, before either machine asks.
        let unmarked: String = text
            .split_inclusive('\n')
            .filter(|line| !line.contains(" mark counting "))
            .collect();
        assert_eq!(unmarked.lines().count() + 1, text.lines().count());
        let unmarked = scratch.file("unmarked.route", unmarked.as_bytes());
        // The report as the command prints it, saved as its user would.
        let report = |name: &str, route: &Path, budget: &str, machine: &[&str]| {
            let arguments = [
                &["--fields", budget, "--render"],
                &["--route", route.to_str().unwrap()][..],
                machine,
            ]
            .concat();
            let (output, _) = run_json(&rom, &arguments);
            (output.status.code(), scratch.file(name, &output.stdout))
        };
        let (status, soon) = report("soon.json", &route, "40", &[]);
        assert_eq!(status, Some(0));
        let (status, late) = report("later.json", &route, "40", &later);
        assert_eq!(status, Some(0));
        // The later machine with too few requests for its question, which
        // it asks after request 6: `counting` alone is matched.
        let (status, short) = report("short.json", &route, "6", &later);
        assert_eq!(status, Some(1));
        let (status, soon_unmarked) = report("soon-unmarked.json", &unmarked, "40", &[]);
        assert_eq!(status, Some(0));
        let (status, late_unmarked) = report("later-unmarked.json", &unmarked, "40", &later);
        assert_eq!(status, Some(0));

        let Some((status, printed)) = compare(&soon, &late, &[]) else {
            return;
        };
        // The machines differ by the eight more fields the later one
        // counts before it asks. `counting` is the earliest action that
        // both matched, at request 0 on both, where it was armed: that
        // is no time to align at, and the comparison fails for it alone.
        // The other three are eight requests later on the later machine,
        // in the same order. The later machine is the same image with a
        // cheat file, which is the one launch setting that differs.
        const COMPLETED: [&str; 2] = ["completed"; 2];
        const AT_ARMING: &str = "fail (alignment_at_arming)";
        let noted = [0, 1, 0, 1];
        let within = [3, 3, 0, 0, 0];
        let armed = counts(AT_ARMING, COMPLETED, within, Some(LATE_BY), noted, 30);
        assert_eq!(status, 1, "{printed}");
        assert!(printed.ends_with(&armed), "{printed}");
        assert!(
            printed.contains("\nSetup differs, not judged: cheats\n"),
            "{printed}"
        );
        let digests = [sha256_hex(&image), sha256_hex(text.as_bytes())];
        let names = ["counting", "asked", "question", "answered"];
        for shown in digests.iter().map(String::as_str).chain(names) {
            assert!(printed.contains(shown), "{shown}: {printed}");
        }
        // The counts alone name no action and no digest.
        let (status, printed) = compare(&soon, &late, &["--counts-only"]).unwrap();
        assert_eq!((status, printed.as_str()), (1, armed.as_str()));
        // A window of the difference holds the three, and one request
        // less does not.
        let (status, printed) = compare(&soon, &late, &["--counts-only", "--window", "8"]).unwrap();
        let expected = counts(AT_ARMING, COMPLETED, within, Some(LATE_BY), noted, 8);
        assert_eq!((status, printed), (1, expected));
        let (status, printed) = compare(&soon, &late, &["--counts-only", "--window", "7"]).unwrap();
        let expected = counts(
            "fail (alignment_at_arming, outside_window)",
            COMPLETED,
            [3, 0, 3, 0, 0],
            Some(LATE_BY),
            noted,
            7,
        );
        assert_eq!((status, printed), (1, expected));
        // Aligned at the question, the answer comes at the same request
        // after it on both machines. `counting` is left out: the
        // reference matched it before the question. `asked` is not, though
        // it is above the question in the file: both look for the white
        // picture, so the reference matched it at the question's own
        // request, and it is judged. Neither was armed at that request.
        let aligned = ["--counts-only", "--align", "question", "--window", "0"];
        let (status, printed) = compare(&soon, &late, &aligned).unwrap();
        let expected = counts("pass", COMPLETED, [2, 2, 0, 0, 0], Some(0), [1, 0, 0, 1], 0);
        assert_eq!((status, printed), (0, expected));
        // The later machine as the reference: the same, eight earlier.
        let (status, printed) = compare(&late, &soon, &["--counts-only"]).unwrap();
        assert_eq!((status, printed), (1, armed));
        // Without `counting`, `asked` is the earliest action that both
        // matched, and the first in the file of the two at that request.
        // Neither machine had asked when it was armed, so the default
        // alignment on it passes: the question and the answer are at the
        // same request after it on both machines.
        let exact = ["--counts-only", "--window", "0"];
        let expected = counts("pass", COMPLETED, [2, 2, 0, 0, 0], Some(0), [0, 0, 0, 1], 0);
        let (status, printed) = compare(&soon_unmarked, &late_unmarked, &exact).unwrap();
        assert_eq!((status, printed), (0, expected.clone()));
        let (status, printed) = compare(&late_unmarked, &soon_unmarked, &exact).unwrap();
        assert_eq!((status, printed), (0, expected));

        // The same facts as JSON.
        let (status, printed) = compare(&soon, &late, &["--json", "--align", "question"]).unwrap();
        assert_eq!(status, 0, "{printed}");
        let result: Value = serde_json::from_str(&printed).unwrap();
        assert_eq!(result["format"], "pinch64-route-comparison");
        assert_eq!(result["verdict"], "pass");
        assert_eq!(result["program_sha256"], digests[0]);
        assert_eq!(result["route_sha256"], digests[1]);
        assert_eq!(result["alignment"]["name"], "question");
        assert_eq!(result["alignment"]["offset"], LATE_BY);
        assert_eq!(result["setup_differences"], serde_json::json!(["cheats"]));
        assert_eq!(result["counts"]["order_inversions"], 0);
        assert_eq!(result["order_pair"], Value::Null);
        let rows: Vec<_> = result["actions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["name"].as_str().unwrap(),
                    row["verdict"].as_str().unwrap(),
                    row["difference"].as_i64(),
                    row["at_arming"].as_str(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                // Offset by the question's eight, request 0 is eight early.
                (
                    "counting",
                    "not_judged",
                    Some(-i64::from(LATE_BY)),
                    Some("both")
                ),
                ("asked", "within", Some(0), None),
                ("question", "aligned", Some(0), None),
                ("answered", "within", Some(0), None),
            ]
        );

        // A candidate that ran out of requests fails, with the three
        // actions it did not match. `counting` is still the alignment.
        let (status, printed) = compare(&soon, &short, &["--counts-only"]).unwrap();
        let expected = counts(
            "fail (candidate_budget_exhausted, alignment_at_arming, not_reached)",
            ["completed", "budget_exhausted"],
            [3, 0, 0, 3, 0],
            None,
            noted,
            30,
        );
        assert_eq!((status, printed), (1, expected));
        // As the reference it is no scoring run.
        let (status, printed) = compare(&short, &soon, &["--counts-only"]).unwrap();
        let expected = counts(
            "fail (reference_not_completed, alignment_at_arming, reference_missing)",
            ["budget_exhausted", "completed"],
            [3, 0, 0, 0, 3],
            None,
            noted,
            30,
        );
        assert_eq!((status, printed), (1, expected));

        // A copy of the route with one idle request more before its press
        // is another file with the same actions, which only
        // `--same-actions` compares, and the result says so. On the same
        // machine A is held one request later and still in time, so the
        // answer shows one request later and nothing else moves: `asked`
        // and `answered` are judged against the question, and the
        // largest difference is that one request.
        let copy = text
            .replace("\n1 0x8000 0 0\n", "\n2 0x8000 0 0\n")
            .replace("\n3 0x0000 0 0\n", "\n4 0x0000 0 0\n")
            .replace("\nend 6\n", "\nend 7\n");
        let changed = copy.lines().zip(text.lines()).filter(|(a, b)| a != b);
        assert_eq!(changed.count(), 3);
        let copy = scratch.file("idle.route", copy.as_bytes());
        let (status, soon_idle) = report("soon-idle.json", &copy, "40", &[]);
        assert_eq!(status, Some(0));
        let differ = |line: String| line.replace('\n', ", route files differ\n");
        let same = ["--same-actions", "--counts-only", "--align", "question"];
        let options = [&same[..], &["--window", "1"]].concat();
        let (status, printed) = compare(&soon, &soon_idle, &options).unwrap();
        let expected = counts("pass", COMPLETED, [2, 2, 0, 0, 0], Some(1), [1, 0, 0, 0], 1);
        assert_eq!((status, printed), (0, differ(expected)));
        let options = [&same[..], &["--window", "0"]].concat();
        let (status, printed) = compare(&soon, &soon_idle, &options).unwrap();
        let expected = counts(
            "fail (outside_window)",
            COMPLETED,
            [2, 1, 1, 0, 0],
            Some(1),
            [1, 0, 0, 0],
            0,
        );
        assert_eq!((status, printed), (1, differ(expected)));
        // One file is compared as before, with the option or without.
        let (status, printed) =
            compare(&soon, &late, &[&same[..], &["--window", "0"]].concat()).unwrap();
        let expected = counts("pass", COMPLETED, [2, 2, 0, 0, 0], Some(0), [1, 0, 0, 1], 0);
        assert_eq!((status, printed), (0, expected));
    }

    #[test]
    fn a_tap_in_a_loop_answers_the_question_on_two_machines() {
        let scratch = Scratch::new("route-loop");
        let image = question_image();
        let rom = scratch.file("question.z64", &image);
        let later = scratch.file("later.cht", LATER.as_bytes());
        let later = ["--cheats", later.to_str().unwrap()];
        // A for one request and nothing for one, again and again until
        // the answer shows, with no picture of the question.
        let text = format!(
            "pinch64-route 1\n\
             program {}\n\
             0 0x8000 0 0\n\
             1 0x0000 0 0\n\
             2 wait answered picture {} {UPPER} tol 1.00 loop 0 max 40\n\
             end 3\n",
            sha256_hex(&image),
            flat(GREEN_LUMA)
        );
        let route = scratch.file("tap.route", text.as_bytes());
        let mut answered = Vec::new();
        for (name, machine) in [("soon", &[][..]), ("later", &later[..])] {
            let script = scratch.0.join(format!("{name}.script"));
            let extra = [
                &["--route", route.to_str().unwrap()],
                &["--route-script-out", script.to_str().unwrap()],
                &["--input-digest"][..],
                machine,
            ]
            .concat();
            let played = play(&scratch, name, &rom, 60, &extra);
            let report = &played.report;
            assert!(played.output.status.success(), "{name}: {report}");
            // The answer is right, and the run goes on for the three
            // requests of the second segment.
            let timeline = &played.timeline;
            let right = first(timeline, Shown::Right);
            assert_eq!(timeline.len() as u32, right + 1 + 3, "{name}: {timeline:?}");
            assert!(!timeline.contains(&Shown::TooLate), "{name}: {timeline:?}");
            assert_eq!(
                report["route"]["actions"],
                serde_json::json!([matched(report, "answered", "wait", 2, right, 1)]),
                "{name}"
            );
            assert_eq!(report["route"]["status"], "completed", "{name}");
            // The segment's fields 0 and 1 are requests 0 and 1, and from
            // request 2 the wait is pending and they repeat: A on each
            // even request and nothing on each odd one, up to the request
            // that shows the answer. The second segment is at rest.
            let mut expected = format!("program {}\nstart boot\n", sha256_hex(&image));
            for request in 0..=right {
                let buttons = if request.is_multiple_of(2) { 0x8000 } else { 0 };
                expected += &format!("{request} 0x{buttons:04X} 0 0\n");
            }
            if right.is_multiple_of(2) {
                expected += &format!("{} 0x0000 0 0\n", right + 1);
            }
            expected += &format!("end {}\n", right + 4);
            assert_eq!(
                std::fs::read_to_string(&script).unwrap(),
                expected,
                "{name}"
            );
            replays(&rom, &script, right + 4, machine, report);
            answered.push(right);
        }
        // The later machine asks eight requests later, a whole number of
        // the loop's two requests, so the same tap of the loop answers.
        assert_eq!(answered[1] - answered[0], LATE_BY);
    }

    #[test]
    fn two_waits_hold_and_drive_every_controller() {
        let scratch = Scratch::new("route-ports");
        let image = question_image();
        let rom = scratch.file("question.z64", &image);
        let (white, green) = (flat(WHITE_LUMA), flat(GREEN_LUMA));
        // Tabs between words and a carriage return before each line
        // feed, as an editor elsewhere may leave them.
        let text = format!(
            "pinch64-route 1\n\
             program {}\n\
             # Controller 2 holds B, and controller 3 comes and goes.\n\
             0 port 2 0x4000 0 0\n\
             1 port\t3 0x0020\t-7 9\n\
             2\tport 3 none\t# unplugged\n\
             2 wait question picture {white} {INSIDE} tol 1.00 hold 2 max 40\n\
             0 port 4 0x1000 0 0\n\
             1 0x8000 0 0\n\
             2\twait\tanswered\tpicture\t{green}\t{UPPER}\ttol\t1.00\thold\t3\tmax\t10\n\
             1 port 2 0x0010 0 0\n\
             end 3\n",
            sha256_hex(&image)
        )
        .replace('\n', "\r\n");
        let route = scratch.file("ports.route", text.as_bytes());
        let script = scratch.0.join("ports.script");
        let extra = [
            "--route",
            route.to_str().unwrap(),
            "--route-script-out",
            script.to_str().unwrap(),
            "--input-digest",
        ];
        let played = play(&scratch, "shots", &rom, 60, &extra);
        let report = &played.report;
        assert!(played.output.status.success(), "{report}");
        let timeline = &played.timeline;
        let asked = first(timeline, Shown::Question);
        let right = first(timeline, Shown::Right);
        // The question shows for two requests, and the second segment
        // starts after them. Its wait is armed at its field 2, when the
        // answer may already show, and holds for three requests. The
        // third segment starts after those and runs three requests.
        let second = asked + 2;
        let answered = right.max(second + 2);
        let third = answered + 3;
        assert_eq!(timeline.len() as u32, third + 3, "{timeline:?}");
        assert_eq!(
            report["route"]["actions"],
            serde_json::json!([
                matched(report, "question", "wait", 2, asked, 2),
                matched(report, "answered", "wait", second + 2, answered, 3),
            ])
        );
        assert_eq!(report["route"]["sha256"], sha256_hex(text.as_bytes()));
        // Each segment starts with controller 1 at rest and no other,
        // and holds its last input while its wait is pending.
        assert_eq!(
            std::fs::read_to_string(&script).unwrap(),
            format!(
                "program {}\n\
                 start boot\n\
                 0 0x0000 0 0\n\
                 0 port 2 0x4000 0 0\n\
                 1 port 3 0x0020 -7 9\n\
                 2 port 3 none\n\
                 {second} port 2 none\n\
                 {second} port 4 0x1000 0 0\n\
                 {} 0x8000 0 0\n\
                 {third} 0x0000 0 0\n\
                 {third} port 4 none\n\
                 {} port 2 0x0010 0 0\n\
                 end {}\n",
                sha256_hex(&image),
                second + 1,
                third + 1,
                third + 3
            )
        );
        replays(&rom, &script, third + 3, &[], report);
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
                    "timing": exact_timing(),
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
        // The resolved script's directory does not exist, so the script
        // is not written, which is a failure of its own.
        let unwritten = scratch.0.join("missing").join("short.script");
        let short = [
            &extra[..2],
            &["--route-script-out", unwritten.to_str().unwrap()],
        ]
        .concat();
        let played = play(&scratch, "short", &rom, 3, &short);
        let report = &played.report;
        assert_eq!(played.output.status.code(), Some(1), "{report}");
        assert_eq!(played.timeline, [Shown::Counting; 3]);
        assert_eq!(report["route"]["status"], "budget_exhausted");
        assert_eq!(report["route"]["actions"][0]["status"], "pending");
        assert_eq!(report["route"]["actions"][0]["armed_request"], 1);
        assert_eq!(report["route"]["actions"][1]["status"], "not_armed");
        assert_eq!(
            report["route"]["script_out"],
            serde_json::json!({"requests": 3, "written": false, "sha256": null})
        );
        assert!(!unwritten.exists());
        let stderr = String::from_utf8_lossy(&played.output.stderr);
        assert!(stderr.contains("--route-script-out"), "{stderr}");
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

    /// How many reads of controller 1 each request completed: the `count`
    /// that `--controller-polls` reports, and 0 for a request without one.
    fn reads_of(report: &Value) -> Vec<u64> {
        fields(report)
            .iter()
            .map(|field| field["polls"][0]["count"].as_u64().unwrap_or(0))
            .collect()
    }

    /// A route whose first segment waits for the question by requests and
    /// whose second counts reads: A from its read 1 up to read 4, and
    /// controller 2 plugged in with B from read 5, to the end at read 8.
    fn read_route(rom: &[u8]) -> String {
        format!(
            "pinch64-route 1\n\
             program {}\n\
             2 wait question picture {} {INSIDE} tol 1.00 hold 2 max 40\n\
             count reads\n\
             0 mark answered picture {} {UPPER} tol 1.00 max 12\n\
             1 0x8000 0 0\n\
             4 0x0000 0 0\n\
             5 port 2 0x4000 0 0\n\
             end 8\n",
            sha256_hex(rom),
            flat(WHITE_LUMA),
            flat(GREEN_LUMA)
        )
    }

    /// What [`read_route`]'s second segment gives for the read `read` of
    /// controller 1 since its first request, written out from its lines:
    /// controller 1's buttons, and controller 2's where it is plugged in.
    fn play_at(read: u64) -> (u16, Option<u16>) {
        let buttons = if (1..4).contains(&read) { 0x8000 } else { 0 };
        (buttons, (read >= 5).then_some(0x4000))
    }

    /// The four bytes a controller answers a read with for `buttons` and
    /// a stick at rest.
    fn reply(buttons: u16) -> Value {
        let [high, low] = buttons.to_be_bytes();
        serde_json::json!([high, low, 0, 0])
    }

    #[test]
    fn a_segment_that_counts_reads_gives_each_read_its_input() {
        let scratch = Scratch::new("route-reads");
        // A guest that reads its controllers once in each field, as a
        // game in play does, and one that reads them twice.
        for polls in [1, 2] {
            let name = format!("polls-{polls}");
            let image = question_image_polling(polls);
            let rom = scratch.file(&format!("{name}.z64"), &image);
            let text = read_route(&image);
            let route = scratch.file(&format!("{name}.route"), text.as_bytes());
            let script = scratch.0.join(format!("{name}.script"));
            let extra = [
                "--route",
                route.to_str().unwrap(),
                "--route-script-out",
                script.to_str().unwrap(),
                "--input-digest",
            ];
            // The run as its user starts it: nothing asks for the reads.
            let played = play(&scratch, &name, &rom, 40, &extra);
            let report = &played.report;
            assert!(played.output.status.success(), "{name}: {report}");
            assert!(
                fields(report)
                    .iter()
                    .all(|field| field.get("polls").is_none()),
                "{name}: {report}"
            );
            // The same run with the reads of each request reported. They
            // change nothing else of the report.
            let observed = scratch.0.join(format!("{name}-observed.script"));
            let extra = [
                &extra[..2],
                &["--route-script-out", observed.to_str().unwrap()],
                &["--input-digest", "--controller-polls"],
            ]
            .concat();
            let polled = play(&scratch, &format!("{name}-observed"), &rom, 40, &extra);
            assert!(polled.output.status.success(), "{name}: {}", polled.report);
            let mut same = polled.report.clone();
            for field in same["fields"].as_array_mut().unwrap() {
                assert!(field.as_object_mut().unwrap().remove("polls").is_some());
            }
            assert_eq!(&same, report, "{name}");
            assert_eq!(
                std::fs::read(&observed).unwrap(),
                std::fs::read(&script).unwrap(),
                "{name}"
            );

            // The question shows for two requests, and the second segment
            // starts after them with no read counted. Each request has the
            // input the segment gives for the reads counted before it, to
            // the request in which the count reaches the end at 8. A read
            // after a request's first is late where the segment gives it
            // another input than the request held.
            let timeline = &played.timeline;
            let asked = first(timeline, Shown::Question);
            let second = asked + 2;
            let reads = reads_of(&polled.report);
            let (mut counted, mut late, mut request) = (0, 0, second as usize);
            while counted < 8 {
                assert!(request < reads.len(), "{name}: {reads:?}");
                let (held, other) = play_at(counted);
                // What the guest read from each controller in the request.
                let replies = &fields(&polled.report)[request]["polls"];
                if reads[request] > 0 {
                    assert_eq!(replies[0]["bytes"], reply(held), "{name}: {request}");
                }
                if reads[request] > 1 {
                    assert_eq!(
                        replies[0]["first"]["bytes"],
                        reply(held),
                        "{name}: {request}"
                    );
                }
                match other {
                    Some(buttons) if reads[request] > 0 => {
                        assert_eq!(replies[1]["bytes"], reply(buttons), "{name}: {request}");
                    }
                    _ => assert_eq!(replies[1], Value::Null, "{name}: {request}"),
                }
                late += (1..reads[request])
                    .filter(|read| play_at(counted + read) != (held, other))
                    .count();
                counted += reads[request];
                request += 1;
            }
            let requests = request as u32;
            assert_eq!(timeline.len() as u32, requests, "{name}: {reads:?}");
            // This guest reads `polls` times in each request of play, so
            // the segment's eight reads are 8 or 4 requests. With two reads
            // a request, reads 1 and 5 are each the second of a request,
            // and they are the reads at which the segment's input changes:
            // A, and controller 2. Both are late.
            let in_play = &reads[second as usize..];
            assert!(
                in_play.iter().all(|&count| count == polls as u64),
                "{name}: {reads:?}"
            );
            assert_eq!(requests - second, 8 / polls as u32, "{name}");
            assert_eq!((counted, late), (8, 2 * (polls - 1)), "{name}");
            // A is held from the segment's second request either way: it
            // begins at read 1, or with two reads a request at read 2.
            let right = first(timeline, Shown::Right);
            assert!(
                (second + 1..=second + 2).contains(&right),
                "{name}: {timeline:?}"
            );
            assert!(!timeline.contains(&Shown::TooLate), "{name}: {timeline:?}");
            let resolved = std::fs::read(&script).unwrap();
            assert_eq!(
                report["route"],
                serde_json::json!({
                    "sha256": sha256_hex(text.as_bytes()),
                    "timing": exact_timing(),
                    "grid": "32x24",
                    "status": "completed",
                    "actions": [
                        matched(report, "question", "wait", 2, asked, 2),
                        matched(report, "answered", "mark", second, right, 1),
                    ],
                    "reads": {"segments": 1, "counted": counted, "late": late},
                    "script_out": {
                        "requests": requests,
                        "written": true,
                        "sha256": sha256_hex(&resolved),
                    },
                }),
                "{name}"
            );
            // The resolved script is by request, and repeats the run.
            replays(&rom, &script, requests, &[], report);

            // Text mode says the same in one line.
            let arguments = [
                "--fields",
                "40",
                "--render",
                "--route",
                route.to_str().unwrap(),
            ];
            let (output, printed) = run_text(&rom, &arguments);
            assert!(output.status.success(), "{name}: {printed}");
            let lines: Vec<_> = printed
                .lines()
                .filter(|line| line.starts_with("Route"))
                .collect();
            assert_eq!(
                lines,
                [
                    format!(
                        "Route completed grid 32x24 SHA-256 {}",
                        sha256_hex(text.as_bytes())
                    ),
                    format!("Route reads segments 1 counted {counted} late {late}"),
                ],
                "{name}: {printed}"
            );

            // The same lines by requests: a route without `count reads`
            // reports nothing of reads, with their observation or without.
            let by_requests = text.replace("count reads\n", "");
            assert_ne!(by_requests, text);
            let route = scratch.file(&format!("{name}-requests.route"), by_requests.as_bytes());
            let arguments = ["--route", route.to_str().unwrap(), "--input-digest"];
            let plain = play(&scratch, &format!("{name}-requests"), &rom, 40, &arguments);
            assert!(plain.output.status.success(), "{name}: {}", plain.report);
            assert_eq!(
                plain.report["route"],
                serde_json::json!({
                    "sha256": sha256_hex(by_requests.as_bytes()),
                    "timing": exact_timing(),
                    "grid": "32x24",
                    "status": "completed",
                    "actions": [
                        matched(&plain.report, "question", "wait", 2, asked, 2),
                        matched(
                            &plain.report,
                            "answered",
                            "mark",
                            second,
                            first(&plain.timeline, Shown::Right),
                            1
                        ),
                    ],
                }),
                "{name}"
            );
            // Its end at field 8 is eight requests, whatever they read.
            assert_eq!(plain.timeline.len() as u32, second + 8, "{name}");
            assert!(
                fields(&plain.report)
                    .iter()
                    .all(|field| field.get("polls").is_none()),
                "{name}"
            );
            let (output, printed) = run_text(
                &rom,
                &["--fields", "40", "--render", "--route", arguments[1]],
            );
            assert!(output.status.success(), "{name}: {printed}");
            assert!(!printed.contains("Route reads"), "{name}: {printed}");
            // With one read a request the two count the same, and the runs
            // are the same run.
            if polls == 1 {
                assert_eq!(fields(&plain.report), fields(report), "{name}");
                assert_eq!(plain.report["state_digest"], report["state_digest"]);
            } else {
                assert_ne!(plain.report["state_digest"], report["state_digest"]);
            }
        }
    }

    #[test]
    fn a_segment_that_counts_reads_waits_for_a_game_that_reads() {
        let scratch = Scratch::new("route-no-reads");
        // This guest reads its controllers once, before it starts the VI,
        // and never in a field.
        let image = question_image_polling(0);
        let rom = scratch.file("deaf.z64", &image);
        let text = format!(
            "pinch64-route 1\n\
             program {}\n\
             count reads\n\
             1 0x8000 0 0\n\
             2 wait question picture {} {INSIDE} tol 1.00 max 3\n\
             end 0\n",
            sha256_hex(&image),
            flat(WHITE_LUMA)
        );
        let route = scratch.file("deaf.route", text.as_bytes());
        let script = scratch.0.join("deaf.script");
        let extra = [
            "--route",
            route.to_str().unwrap(),
            "--route-script-out",
            script.to_str().unwrap(),
            "--controller-polls",
        ];
        let played = play(&scratch, "shots", &rom, 12, &extra);
        let report = &played.report;
        assert_eq!(played.output.status.code(), Some(1), "{report}");
        // Request 0 has the guest's one read, so the count is 1 from
        // request 1 on, where the segment's field 1 holds A. No later
        // request reads: the guest never takes the A, the count never
        // reaches the wait's field 2, and the wait is never armed, so its
        // `max` never starts. The question shows and passes, and the run
        // takes every request of --fields.
        let timeline = &played.timeline;
        assert_eq!(timeline.len(), 12);
        assert!(timeline.contains(&Shown::Question), "{timeline:?}");
        assert_eq!(timeline[11], Shown::TooLate, "{timeline:?}");
        let reads = reads_of(report);
        assert_eq!(reads, [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let counted = 1;
        let resolved = std::fs::read(&script).unwrap();
        assert_eq!(
            String::from_utf8(resolved.clone()).unwrap(),
            format!(
                "program {}\nstart boot\n0 0x0000 0 0\n1 0x8000 0 0\nend 12\n",
                sha256_hex(&image)
            )
        );
        assert_eq!(
            report["route"],
            serde_json::json!({
                "sha256": sha256_hex(text.as_bytes()),
                    "timing": exact_timing(),
                "grid": "32x24",
                "status": "budget_exhausted",
                "actions": [{
                    "name": "question",
                    "kind": "wait",
                    "status": "not_armed",
                    "armed_request": null,
                    "best": null,
                }],
                "reads": {"segments": 1, "counted": counted, "late": 0},
                "script_out": {
                    "requests": 12,
                    "written": true,
                    "sha256": sha256_hex(&resolved),
                },
            })
        );
        let stderr = String::from_utf8_lossy(&played.output.stderr);
        assert!(
            stderr.contains(
                "--route: budget_exhausted: the requests of --fields ended before the route's end"
            ),
            "{stderr}"
        );
    }
}
