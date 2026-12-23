// SPDX-License-Identifier: GPL-3.0-or-later

//! `pinch64 cartridge rollback` against plain `cartridge run` of the same
//! confirmed script. The plain run is the independent expectation: a
//! correct rollback session reports its replay trace exactly, whatever it
//! predicted on the way.

use super::*;

/// Where the guest keeps its running digest of every poll reply.
const DIGEST: u32 = 0xb80;

/// Copy `bytes` bytes of RDRAM at `from` to the start of SRAM through PI
/// DMA, as `count_sram` does. Uses t0 to t4.
fn sram_write(from: u32, bytes: u32) -> Vec<u32> {
    let mut code = vec![
        0x3c08_a460,               // t0 = PI
        0x3c09_0800,               // t1 = SRAM, PI address 0x0800_0000
        0x340a_0000 | from,        // t2 = RDRAM source
        0x340b_0000 | (bytes - 1), // t3 = length minus one
        0xad0a_0000,               // PI_DRAM_ADDR
        0xad09_0004,               // PI_CART_ADDR
        0xad0b_0008,               // PI_RD_LEN copies RDRAM to SRAM
    ];
    code.extend(pi_wait());
    code
}

/// Declare 32 KiB SRAM through libdragon's header extension.
fn with_sram(mut rom: Vec<u8>) -> Vec<u8> {
    rom[0x3c..0x40].copy_from_slice(b"EDE\x30");
    rom
}

/// Poll all four ports continuously. After each poll, fold the 28 reply
/// bytes into a rotating sum at `DIGEST`, store the sum into the
/// framebuffer at an offset it picks, and queue the replies and the sum as
/// audio whenever AI has room, so that RDRAM, the picture and the sound
/// all depend on the whole input history. With `save`, also write the sum
/// to SRAM after each poll.
pub(super) fn history_image(save: bool) -> Vec<u8> {
    let mut code = poll_four_ports();
    code.push(0x3c08_a450); // t0 = AI
    for (offset, value) in [(0x10, DACRATE), (0x14, 15), (0x08, 1)] {
        code.extend(store(offset, value));
    }
    code.extend(video());
    let top = code.len();
    code.extend(poll_four_ports());
    code.extend([
        0x3c0c_a000,          // t4 = uncached RDRAM
        0x8d8d_0000 | DIGEST, // t5 = the sum
    ]);
    for word in 0..7 {
        code.extend([
            0x8d8e_0000 | (REPLY + 4 * word), // t6 = a reply word
            0x000d_7840,                      // t7 = t5 << 1
            0x000d_c7c2,                      // t8 = t5 >> 31
            0x01f8_6825,                      // t5 = t7 | t8
            0x01ae_6821,                      // t5 += t6
        ]);
    }
    code.extend([
        0xad8d_0000 | DIGEST, // store the sum
        0x31ae_0ffc,          // t6 = sum & 0xffc
        0x3c0f_a010,          // t7 = uncached FB
        0x01ee_7821,          // t7 += t6
        0xaded_0000,          // sw t5, 0(t7)
    ]);
    if save {
        code.extend(sram_write(DIGEST, 4));
    }
    code.extend([
        0x3c08_a450, // t0 = AI
        0x8d09_000c, // t1 = AI_STATUS
        0x0520_0007, // bltz t1 (full), past the queue
        0,
    ]);
    code.extend(store(0x00, REPLY)); // AI_DRAM_ADDR: replies, then the sum
    code.extend(store(0x04, 0x48)); // AI_LEN queues 18 frames
    let back = top as i32 - code.len() as i32 - 1;
    code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    let rom = image(&code, &poll_frame());
    if save { with_sram(rom) } else { rom }
}

/// Four connected ports whose states change at different rates, so that
/// repeating a late port's last state mispredicts often.
pub(super) fn history_script(fields: u32) -> String {
    let mut script = String::new();
    for field in 0..fields {
        script.push_str(&format!("{field} {:#06x} 0 0\n", (field % 4) << 12));
        for (port, every) in [(2, 3), (3, 5), (4, 2)] {
            if field % every == 0 {
                let step = field / every;
                script.push_str(&format!(
                    "{field} port {port} {:#06x} {} {}\n",
                    0x8000 >> (step % 8),
                    (step * 7 % 50) as i32 - 25,
                    port * 3
                ));
            }
        }
    }
    script.push_str(&format!("end {fields}\n"));
    script
}

fn rollback_json(image: &Path, extra: &[&str]) -> (Output, Value) {
    rollback_json_with(
        &mut Command::new(env!("CARGO_BIN_EXE_pinch64")),
        image,
        extra,
    )
}

fn rollback_json_with(command: &mut Command, image: &Path, extra: &[&str]) -> (Output, Value) {
    let output = command
        .args(["cartridge", "rollback", "--format", "json"])
        .args(extra)
        .arg(image)
        .output()
        .unwrap();
    let json = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "no JSON ({error}); stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output, json)
}

pub(super) fn traces(report: &Value) -> Vec<String> {
    report["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["replay_trace"].as_str().unwrap().to_owned())
        .collect()
}

/// The plain run's trace lines `expected`, without the picture of each field
/// that `report`'s session last ran as a replay: nobody sees a replayed field.
fn without_replayed_pictures(report: &Value, expected: &[String]) -> Vec<String> {
    report["fields"]
        .as_array()
        .unwrap()
        .iter()
        .zip(expected)
        .map(|(field, line)| {
            if field["replayed"] == true {
                let mut tokens: Vec<&str> = line.split(' ').collect();
                tokens[2] = "-";
                tokens.join(" ")
            } else {
                line.clone()
            }
        })
        .collect()
}

/// Compare rollback sessions with `layouts` of lateness to the plain run of
/// `rom`, with `extra` options on both.
fn check_layouts(name: &str, rom: &[u8], fields: u32, extra: &[&str], layouts: &[&[&str]]) {
    let scratch = Scratch::new(name);
    let rom = scratch.file("guest.z64", rom);
    let input = scratch.file("history.script", history_script(fields).as_bytes());
    let input = input.to_str().unwrap();
    let count = fields.to_string();
    let common = [&["--fields", count.as_str(), "--input", input][..], extra].concat();
    let (output, plain) = run_json(&rom, &[&common[..], &["--replay-trace"]].concat());
    assert!(output.status.success(), "{plain}");
    let expected = traces(&plain);
    assert_eq!(expected.len(), fields as usize);
    let rendered = extra.contains(&"--render");
    for &late in layouts {
        if rendered {
            // Waiting for every replayed field's picture shows exactly the
            // plain run's pictures.
            let pictures = [&common[..], late, &["--replay-pictures"]].concat();
            let (output, report) = rollback_json(&rom, &pictures);
            assert!(output.status.success(), "{late:?}: {report}");
            assert_eq!(traces(&report), expected, "{late:?}");
        }
        let (output, report) = rollback_json(&rom, &[&common[..], late].concat());
        assert!(output.status.success(), "{late:?}: {report}");
        // Replays publish no sound twice and predictions none at all.
        let published = &report["published"];
        assert_eq!(published["requests"], fields, "{late:?}");
        assert_eq!(published["audio"], plain["audio"], "{late:?}");
        assert_eq!(report["complete"], true, "{late:?}");
        assert_eq!(report["halt"], Value::Null, "{late:?}");
        assert_eq!(
            without_replayed_pictures(&report, &expected),
            traces(&report),
            "{late:?}"
        );
        if rendered {
            assert_ne!(traces(&report), expected, "{late:?}: replays left pictures");
        }
        assert!(
            report["fields"]
                .as_array()
                .unwrap()
                .iter()
                .all(|field| field["confirmed"] == true),
            "{late:?}"
        );
        let rollbacks = report["rollback"]["rollbacks"].as_u64().unwrap();
        assert!(rollbacks > 0, "{late:?}: {report}");
        assert!(
            report["rollback"]["replayed_requests"].as_u64().unwrap() >= rollbacks,
            "{late:?}"
        );
    }
}

/// Lateness layouts: three remote seats with their own delays, one
/// participant with three seats, only the first port remote, and every
/// port remote.
const LAYOUTS: [&[&str]; 4] = [
    &["--late", "2=2", "--late", "3=3", "--late", "4=5"],
    &["--late", "2=4", "--late", "3=4", "--late", "4=4"],
    &["--late", "1=1"],
    &[
        "--late", "1=6", "--late", "2=6", "--late", "3=6", "--late", "4=6",
    ],
];

#[test]
fn a_rollback_session_reports_the_plain_runs_trace() {
    // The trace covers the guest's sound too.
    let scratch = Scratch::new("rollback-sound");
    let rom = scratch.file("history.z64", &history_image(false));
    let input = scratch.file("history.script", history_script(8).as_bytes());
    let (output, plain) = run_json(
        &rom,
        &[
            "--fields",
            "8",
            "--input",
            input.to_str().unwrap(),
            "--replay-trace",
        ],
    );
    assert!(output.status.success(), "{plain}");
    assert!(
        traces(&plain).iter().any(|line| !line.ends_with(" -")),
        "{plain}"
    );
    check_layouts("rollback", &history_image(false), 16, &[], &LAYOUTS);
}

#[cfg(feature = "rdp")]
#[test]
fn a_rendered_rollback_session_reports_the_plain_runs_pictures() {
    check_layouts(
        "rollback-rendered",
        &history_image(false),
        12,
        &["--render"],
        &LAYOUTS,
    );
    // Restores rebuild the renderer after RDP work.
    check_layouts(
        "rollback-rdp",
        &rectangle_image(),
        12,
        &["--render"],
        &[LAYOUTS[0]],
    );
    // Predictions leave other colours in the RDP, which restores must take
    // back.
    check_layouts(
        "rollback-rdp-input",
        &input_rectangle_image(false),
        12,
        &["--render"],
        &[LAYOUTS[0], LAYOUTS[2]],
    );
}

/// Poll continuously and, once the RDP has finished the last list, send it
/// a list that fills one row of the rectangle and only then sets the fill
/// colour, taken from port 1's and port 2's high button bytes. Each row is
/// filled in the colour the previous list left in the RDP, and the rows
/// cycle through 64 lines of a framebuffer nobody clears, so a restore that
/// keeps the predicted renderer state shows in later pictures. With
/// `hot_loop`, port 2's byte is instead added to the colour 1024 times in
/// a loop, so generated code computes the RDP's input.
#[cfg(feature = "rdp")]
pub(super) fn input_rectangle_image(hot_loop: bool) -> Vec<u8> {
    const DRAW: u32 = RDP_LIST + 128;
    const COUNTER: u32 = DRAW + 64;
    let mut code = poll_four_ports();
    code.extend(video());
    let top = code.len();
    code.extend(poll_four_ports());
    code.extend([
        0x3c0c_a000,                // t4 = uncached RDRAM
        0x918e_0000 | (REPLY + 3),  // t6 = port 1's high button byte
        0x918f_0000 | (REPLY + 10), // t7 = port 2's high button byte
        0x000e_7200,                // t6 <<= 8
    ]);
    if hot_loop {
        // Port 2's byte reaches the colour only through the loop.
        code.extend([
            0x01c0_5021, // t2 = t6
            0x2409_0400, // t1 = 1024
            0x014f_5021, // loop: t2 += t7
            0x2529_ffff, //       t1 -= 1
            0x1520_fffd, //       bne t1, zero, loop
            0,
            0x314e_ffff, // t6 = t2 & 0xffff
        ]);
    } else {
        code.push(0x01cf_7025); // t6 |= t7
    }
    code.extend([
        0x35ce_0001, // t6 |= 1, alpha
        0x000e_7c00, // t7 = t6 << 16
        0x01cf_7025, // t6 |= t7, both pixels
        0x3c08_a410, // t0 = DPC
        0x8d09_0008, // wait: t1 = DPC_CURRENT
        0x8d0a_0004, //       t2 = DPC_END
        0x152a_fffd, //       bne t1, t2, wait
        0,
        0x8d8d_0000 | COUNTER, // t5 = the list count
        0x25ad_0001,           // t5 += 1
        0xad8d_0000 | COUNTER, // store it
        0x31b8_003f,           // t8 = t5 & 63
        0x2718_0020,           // t8 += 32, the row
        0x0018_c080,           // t8 <<= 2, 10.2 fixed point
        0x3c19_363f,           // t9 = FILL_RECTANGLE, x 255
        0x3739_c000,
        0x0338_c825,               //      | row
        0xad99_0000 | (DRAW + 24), // the lower right corner
        0x3c19_0010,               // t9 = x 64
        0x0338_c825,               //      | row
        0xad99_0000 | (DRAW + 28), // the upper left corner
        0xad8e_0000 | (DRAW + 36), // the SET_FILL_COLOR value
    ]);
    code.extend(store(0x00, DRAW));
    code.extend(store(0x04, DRAW + 48));
    let back = top as i32 - code.len() as i32 - 1;
    code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    let draw = [
        &RED_RECTANGLE[..6],   // colour image, scissor, fill cycle
        &RED_RECTANGLE[8..10], // FILL_RECTANGLE
        &RED_RECTANGLE[6..8],  // SET_FILL_COLOR for the next list
        &RED_RECTANGLE[10..],  // SYNC_FULL
    ]
    .concat();
    let list: Vec<u32> = poll_frame()
        .into_iter()
        .chain([0; 16])
        .chain(draw)
        .collect();
    image(&code, &list)
}

/// Poll continuously, write the first 16 reply bytes to SRAM and port 1's
/// low button byte to port 2's Controller Pak, and halt on an unsupported
/// load when port 1's low button byte is 0x01 while port 2 holds 0x1000.
fn halt_image() -> Vec<u8> {
    let mut code = pak_status_query();
    code.extend(poll_four_ports());
    code.extend(video());
    let top = code.len();
    code.extend(poll_four_ports());
    code.extend(sram_write(REPLY, 16));
    code.extend(pak_write_from(REPLY + 4));
    code.extend([
        0x3c0c_a000,                // t4 = uncached RDRAM
        0x918e_0000 | (REPLY + 4),  // t6 = port 1's low button byte
        0x958f_0000 | (REPLY + 10), // t7 = port 2's buttons
        0x000e_7400,                // t6 <<= 16
        0x01cf_7025,                // t6 |= t7
        0x3c0f_0001,                // t7 = 0x0001_1000
        0x35ef_1000,
        0x15cf_0003, // bne t6, t7, past the load
        0,
        0x3c18_a490, // t8 = an unmapped device address
        0x8f19_0000, // lw t9, 0(t8)
    ]);
    let back = top as i32 - code.len() as i32 - 1;
    code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    with_sram(image(&code, &pak_write_list()))
}

#[test]
fn a_halt_on_a_prediction_is_marked_speculative() {
    let scratch = Scratch::new("rollback-halt");
    let rom = scratch.file("halt.z64", &halt_image());
    // Port 1 holds 0x0001 from request 5; port 2 holds 0x1000 only at
    // requests 2 and 3, so the confirmed run never halts. Port 2 two
    // requests late repeats 0x1000 at request 5 and halts there.
    let script = "0 0x0000 0 0\n0 port 2 0x0000 0 0\n2 port 2 0x1000 0 0\n\
                  4 port 2 0x0000 0 0\n5 0x0001 0 0\nend 8\n";
    let input = scratch.file("halt.script", script.as_bytes());
    let card = scratch.file("card.mpk", &[0xff; PAK_BYTES]);
    let mount = format!("2={}", card.display());
    let common = [
        "--fields",
        "8",
        "--input",
        input.to_str().unwrap(),
        "--port-controller-pak",
        &mount,
    ];
    let (output, plain) = run_json(&rom, &[&common[..], &["--replay-trace"]].concat());
    assert!(output.status.success(), "{plain}");
    let published = scratch.0.join("published.sav");
    let published_card = scratch.0.join("published.mpk");
    let (output, report) = rollback_json(
        &rom,
        &[
            &common[..],
            &[
                "--late",
                "2=2",
                "--save-out",
                published.to_str().unwrap(),
                "--pak-out",
                &format!("2={}", published_card.display()),
            ],
        ]
        .concat(),
    );
    assert_eq!(output.status.code(), Some(1), "{report}");
    assert_eq!(report["complete"], false);
    assert_eq!(report["halt"]["kind"], "unsupported_address", "{report}");
    assert_eq!(report["halt"]["speculative"], true);
    let fields = report["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 6);
    assert_eq!(fields[5]["outcome"], "halted");
    let confirmed: Vec<_> = fields
        .iter()
        .map(|field| field["confirmed"] == true)
        .collect();
    assert_eq!(confirmed, [true, true, true, true, false, false]);
    assert_eq!(traces(&report)[..4], traces(&plain)[..4]);
    // Only the confirmed prefix is published: its save and card are the
    // plain run's after four requests, not what the predicted requests
    // wrote. The halting request wrote port 1's 0x01 to the card.
    assert_eq!(report["published"]["requests"], 4);
    let short = scratch.0.join("four.sav");
    let short_card = scratch.0.join("four.mpk");
    let (output, four) = run_json(
        &rom,
        &[
            "--fields",
            "4",
            "--input",
            input.to_str().unwrap(),
            "--port-controller-pak",
            &mount,
            "--save-out",
            short.to_str().unwrap(),
            "--pak-out",
            &format!("2={}", short_card.display()),
        ],
    );
    assert!(output.status.success(), "{four}");
    assert_eq!(report["save_written"], true);
    assert_eq!(
        report["published"]["save"]["sha256"],
        four["save"]["final_sha256"]
    );
    assert!(std::fs::read(&published).unwrap() == std::fs::read(&short).unwrap());
    let card_bytes = std::fs::read(&short_card).unwrap();
    assert_eq!(card_bytes[0], 0x00);
    assert_eq!(report["paks_written"][1], true);
    assert!(std::fs::read(&published_card).unwrap() == card_bytes);

    // With port 2 local and an empty port 4 late, nothing is predicted:
    // the session halts where the plain run does, and not speculatively.
    let script = "0 0x0000 0 0\n0 port 2 0x0000 0 0\n5 0x0001 0 0\n5 port 2 0x1000 0 0\nend 8\n";
    let input = scratch.file("halt-known.script", script.as_bytes());
    let common = [
        "--fields",
        "8",
        "--input",
        input.to_str().unwrap(),
        "--port-controller-pak",
        &mount,
    ];
    let (output, plain) = run_json(&rom, &[&common[..], &["--replay-trace"]].concat());
    assert_eq!(output.status.code(), Some(1), "{plain}");
    let (output, report) = rollback_json(&rom, &[&common[..], &["--late", "4=2"]].concat());
    assert_eq!(output.status.code(), Some(1), "{report}");
    assert_eq!(report["halt"]["speculative"], false, "{report}");
    assert_eq!(traces(&report), traces(&plain));
    // The halting request is confirmed, so its effects are published too.
    assert_eq!(report["published"]["requests"], 6);
    assert_eq!(report["published"]["audio"], plain["audio"]);
    assert_eq!(
        report["published"]["save"]["sha256"],
        plain["save"]["final_sha256"]
    );
    let card = &report["published"]["controller_paks"][1];
    assert_eq!(card["last_change"], 6, "the halting request writes 0x01");
    assert!(
        report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .all(|field| field["confirmed"] == true)
    );
}

#[test]
fn a_rollback_session_publishes_the_confirmed_save() {
    let scratch = Scratch::new("rollback-save");
    let rom = scratch.file("history.z64", &history_image(true));
    let input = scratch.file("history.script", history_script(16).as_bytes());
    let common = ["--fields", "16", "--input", input.to_str().unwrap()];
    let plain_save = scratch.0.join("plain.sav");
    let (output, plain) = run_json(
        &rom,
        &[&common[..], &["--save-out", plain_save.to_str().unwrap()]].concat(),
    );
    assert!(output.status.success(), "{plain}");
    assert_eq!(plain["save"]["changed"], true, "{plain}");
    for (index, late) in [LAYOUTS[0], LAYOUTS[3]].into_iter().enumerate() {
        let out = scratch.0.join(format!("{index}.sav"));
        let (output, report) = rollback_json(
            &rom,
            &[&common[..], late, &["--save-out", out.to_str().unwrap()]].concat(),
        );
        assert!(output.status.success(), "{late:?}: {report}");
        assert!(report["rollback"]["rollbacks"].as_u64().unwrap() > 0);
        let save = &report["published"]["save"];
        assert_eq!(save["sha256"], plain["save"]["final_sha256"], "{late:?}");
        assert!(save["changes"].as_u64().unwrap() > 1, "{late:?}: {report}");
        assert!(std::fs::read(&out).unwrap() == std::fs::read(&plain_save).unwrap());
    }
    // With a checkpoint before every fourth request only, repairs start
    // from older checkpoints and run published requests again. They must
    // reproduce what was published, which is not published twice.
    let out = scratch.0.join("sparse.sav");
    let (output, report) = rollback_json(
        &rom,
        &[
            &common[..],
            LAYOUTS[3],
            &[
                "--checkpoint-every",
                "4",
                "--save-out",
                out.to_str().unwrap(),
            ],
        ]
        .concat(),
    );
    assert!(output.status.success(), "{report}");
    let published = &report["published"];
    assert!(
        published["rechecked_requests"].as_u64().unwrap() > 0,
        "{report}"
    );
    assert_eq!(published["audio"], plain["audio"]);
    assert_eq!(published["save"]["sha256"], plain["save"]["final_sha256"]);
    assert!(std::fs::read(&out).unwrap() == std::fs::read(&plain_save).unwrap());

    // Without a save board there is nothing to write.
    let other = scratch.file("plain.z64", &history_image(false));
    let missing = scratch.0.join("missing.sav");
    let (output, report) = rollback_json(
        &other,
        &[
            &common[..],
            &["--late", "1=1", "--save-out", missing.to_str().unwrap()],
        ]
        .concat(),
    );
    assert_eq!(output.status.code(), Some(1), "{report}");
    assert_eq!(report["save_written"], false);
    assert_eq!(report["published"]["save"], Value::Null);
    assert!(!missing.exists());
}

/// `script` (from [`history_script`]) with every entry `by` requests
/// later and all four ports connected at rest before, cut at `fields`.
pub(super) fn delayed_script(script: &str, by: u32, fields: u32) -> String {
    let mut delayed = String::from("0 0x0000 0 0\n");
    for port in 2..=4 {
        delayed.push_str(&format!("0 port {port} 0x0000 0 0\n"));
    }
    for line in script.lines() {
        let (field, rest) = line.split_once(' ').unwrap();
        if field == "end" {
            continue;
        }
        let field = field.parse::<u32>().unwrap() + by;
        if field < fields {
            delayed.push_str(&format!("{field} {rest}\n"));
        }
    }
    delayed.push_str(&format!("end {fields}\n"));
    delayed
}

#[test]
fn a_delay_session_runs_the_script_late_without_predicting() {
    let scratch = Scratch::new("rollback-delay");
    let rom = scratch.file("history.z64", &history_image(true));
    let script = history_script(16);
    let input = scratch.file("history.script", script.as_bytes());
    let common = ["--fields", "16", "--input", input.to_str().unwrap()];
    for (late, delay) in [(LAYOUTS[0], 5), (LAYOUTS[3], 6)] {
        // The independent expectation: a plain run of the delayed script.
        let delayed = scratch.file(
            &format!("delayed-{delay}.script"),
            delayed_script(&script, delay, 16).as_bytes(),
        );
        let plain_save = scratch.0.join(format!("plain-{delay}.sav"));
        let (output, plain) = run_json(
            &rom,
            &[
                "--fields",
                "16",
                "--input",
                delayed.to_str().unwrap(),
                "--replay-trace",
                "--save-out",
                plain_save.to_str().unwrap(),
            ],
        );
        assert!(output.status.success(), "{plain}");
        let out = scratch.0.join(format!("delay-{delay}.sav"));
        let (output, report) = rollback_json(
            &rom,
            &[
                &common[..],
                late,
                &["--delay", "--save-out", out.to_str().unwrap()],
            ]
            .concat(),
        );
        assert!(output.status.success(), "{late:?}: {report}");
        assert_eq!(report["mode"], "delay");
        assert_eq!(report["input_delay"], delay);
        assert_eq!(traces(&report), traces(&plain), "{late:?}");
        let rollback = &report["rollback"];
        assert_eq!(rollback["rollbacks"], 0);
        assert_eq!(rollback["capture"]["count"], 0);
        assert_eq!(rollback["checkpoint_bytes"], Value::Null);
        assert!(
            report["fields"]
                .as_array()
                .unwrap()
                .iter()
                .all(|field| field["confirmed"] == true)
        );
        assert_eq!(report["published"]["requests"], 16);
        assert_eq!(report["published"]["audio"], plain["audio"]);
        assert!(std::fs::read(&out).unwrap() == std::fs::read(&plain_save).unwrap());
        // Rollback reports the undelayed script instead.
        let (_, rolled) = rollback_json(&rom, &[&common[..], late].concat());
        assert_eq!(rolled["mode"], "rollback");
        assert_eq!(rolled["input_delay"], 0);
        assert_ne!(traces(&rolled), traces(&report));
    }
}

/// Query every port's status once, so each Pak reports its insertion, then
/// poll continuously and, after each poll, start port 2's Rumble Pak motor
/// while port 1 holds A and stop it otherwise (writes to 0xc000, as in
/// `mixed_pak_image`).
fn rumble_image() -> Vec<u8> {
    const MOTOR_ON: u32 = RDP_LIST + 128;
    const MOTOR_OFF: u32 = RDP_LIST + 192;
    let mut code = vec![0x3c08_a000]; // t0 = uncached RDRAM
    for (offset, word) in [
        (0, 0x0103_0000),
        (4, 0x0000_0103),
        (8, 0x0000_0000),
        (12, 0x0103_0000),
        (16, 0x0000_0103),
        (20, 0x0000_0000),
        (24, 0xfe00_0000),
        (60, 1),
    ] {
        code.extend(store(PAK_STATUS_FRAME + offset, word));
    }
    code.extend(joybus_exchange(PAK_STATUS_FRAME, PAK_REPLIES));
    code.extend(poll_four_ports());
    code.extend(video());
    let top = code.len();
    code.extend(poll_four_ports());
    let on = joybus_exchange(MOTOR_ON, PAK_REPLIES);
    let off = joybus_exchange(MOTOR_OFF, PAK_REPLIES);
    let length = on.len() as u32;
    code.extend([
        0x3c0c_a000,                // t4 = uncached RDRAM
        0x918e_0000 | (REPLY + 3),  // t6 = port 1's high button byte
        0x31ce_0080,                // t6 &= A
        0x11c0_0000 | (3 + length), // beq t6, zero, to the stop
        0,
    ]);
    code.extend(on);
    code.extend([0x1000_0000 | (1 + length), 0]); // b past the stop
    code.extend(off);
    let back = top as i32 - code.len() as i32 - 1;
    code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    let motor = |value| {
        let mut command = [value; 35];
        command[..3].copy_from_slice(&[0x03, 0xc0, 0x1b]);
        pak_frame(2, &command, 1)
    };
    let frames = [motor(1), motor(0)];
    let list: Vec<u32> = poll_frame()
        .into_iter()
        .chain([0; 16])
        .chain(
            frames
                .as_flattened()
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .map(u32::from_be_bytes),
        )
        .collect();
    image(&code, &list)
}

#[test]
fn a_rollback_session_publishes_only_confirmed_rumble() {
    let scratch = Scratch::new("rollback-rumble");
    let rom = scratch.file("rumble.z64", &rumble_image());
    // Port 1 holds A for requests 3 to 5, 9 to 10 and 14. The last is
    // inside the final window, where the live motor (predicted from
    // request 11) differs from the confirmed one.
    let script = "0 0x0000 0 0\n0 port 2 0x0000 0 0\n3 0x8000 0 0\n6 0x0000 0 0\n\
                  9 0x8000 0 0\n11 0x0000 0 0\n14 0x8000 0 0\n15 0x0000 0 0\nend 16\n";
    let input = scratch.file("rumble.script", script.as_bytes());
    let common = [
        "--fields",
        "16",
        "--input",
        input.to_str().unwrap(),
        "--port-rumble-pak",
        "2",
    ];
    let (output, plain) = run_json(
        &rom,
        &[
            "--fields",
            "16",
            "--input",
            input.to_str().unwrap(),
            "--port-rumble-pak",
            "2",
            "--replay-trace",
        ],
    );
    assert!(output.status.success(), "{plain}");
    let mut expected = plain["paks"][1].clone();
    assert_eq!(expected["kind"], "rumble", "{plain}");
    assert!(expected["on_requests"].as_u64().unwrap() >= 5, "{plain}");
    expected.as_object_mut().unwrap().remove("kind");
    for checkpoints in ["1", "4"] {
        let (output, report) = rollback_json(
            &rom,
            &[
                &common[..],
                &["--late", "1=3", "--checkpoint-every", checkpoints],
            ]
            .concat(),
        );
        assert!(output.status.success(), "{report}");
        assert!(report["rollback"]["rollbacks"].as_u64().unwrap() > 0);
        assert_eq!(traces(&report), traces(&plain));
        let rumble = &report["published"]["rumble"];
        assert_eq!(rumble[0], Value::Null);
        assert_eq!(rumble[1], expected, "{report}");
    }
    // A delay session applies the script three requests late.
    let shifted = scratch.file(
        "shifted.script",
        b"0 0x0000 0 0\n0 port 2 0x0000 0 0\n6 0x8000 0 0\n9 0x0000 0 0\n\
          12 0x8000 0 0\n14 0x0000 0 0\nend 16\n",
    );
    let (output, plain) = run_json(
        &rom,
        &[
            "--fields",
            "16",
            "--input",
            shifted.to_str().unwrap(),
            "--port-rumble-pak",
            "2",
        ],
    );
    assert!(output.status.success(), "{plain}");
    let mut expected = plain["paks"][1].clone();
    expected.as_object_mut().unwrap().remove("kind");
    let (output, report) =
        rollback_json(&rom, &[&common[..], &["--late", "1=3", "--delay"]].concat());
    assert!(output.status.success(), "{report}");
    assert_eq!(report["published"]["rumble"][1], expected, "{report}");
}

/// Where [`pak_write_list`] keeps the Joybus frame of [`pak_write_from`].
const PAK_WRITE: u32 = RDP_LIST + 128;

/// Query every port's status once, so each Pak reports its insertion.
fn pak_status_query() -> Vec<u32> {
    let mut code = vec![0x3c08_a000]; // t0 = uncached RDRAM
    for (offset, word) in [
        (0, 0x0103_0000),
        (4, 0x0000_0103),
        (8, 0x0000_0000),
        (12, 0x0103_0000),
        (16, 0x0000_0103),
        (20, 0x0000_0000),
        (24, 0xfe00_0000),
        (60, 1),
    ] {
        code.extend(store(PAK_STATUS_FRAME + offset, word));
    }
    code.extend(joybus_exchange(PAK_STATUS_FRAME, PAK_REPLIES));
    code
}

/// Write the poll reply byte at `reply` and 31 zero bytes to block 0 of
/// port 2's Controller Pak.
fn pak_write_from(reply: u32) -> Vec<u32> {
    let mut code = vec![
        0x3c0c_a000,                   // t4 = uncached RDRAM
        0x918e_0000 | reply,           // t6 = the reply byte
        0xa18e_0000 | (PAK_WRITE + 6), // the first data byte of the write
    ];
    code.extend(joybus_exchange(PAK_WRITE, PAK_REPLIES));
    code
}

/// The poll frame, then at [`PAK_WRITE`] the frame of [`pak_write_from`].
fn pak_write_list() -> Vec<u32> {
    let mut command = [0; 35];
    command[0] = 0x03; // write 32 bytes at address 0 (address CRC 0)
    let frame = pak_frame(2, &command, 1);
    poll_frame()
        .into_iter()
        .chain([0; 16])
        .chain(
            frame
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .map(u32::from_be_bytes),
        )
        .collect()
}

/// Poll continuously and, after each poll, write port 1's high button byte
/// to port 2's Controller Pak. The card's bytes depend only on the latest
/// write, so they show which request's input it came from.
fn pak_write_image() -> Vec<u8> {
    let mut code = pak_status_query();
    code.extend(poll_four_ports());
    code.extend(video());
    let top = code.len();
    code.extend(poll_four_ports());
    code.extend(pak_write_from(REPLY + 3));
    let back = top as i32 - code.len() as i32 - 1;
    code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    image(&code, &pak_write_list())
}

#[test]
fn a_rollback_session_publishes_each_confirmed_controller_pak_to_its_owner() {
    let scratch = Scratch::new("rollback-controller-pak");
    let rom = scratch.file("pak.z64", &pak_write_image());
    // Port 1 holds A for requests 3 to 5, 9 to 10 and 14, as in the Rumble
    // Pak test. Port 2's card starts erased, so the first write changes it
    // and each change of A changes it again: 7 changes, the last after
    // request 16 counted from 1.
    let script = "0 0x0000 0 0\n0 port 2 0x0000 0 0\n3 0x8000 0 0\n6 0x0000 0 0\n\
                  9 0x8000 0 0\n11 0x0000 0 0\n14 0x8000 0 0\n15 0x0000 0 0\nend 16\n";
    let input = scratch.file("pak.script", script.as_bytes());
    let card = scratch.file("card.mpk", &[0xff; PAK_BYTES]);
    // Port 1's card is never written, so its file is the card mounted.
    let first = scratch.file("first.mpk", &[0xaa; PAK_BYTES]);
    let common = [
        "--fields",
        "16",
        "--input",
        input.to_str().unwrap(),
        "--controller-pak",
        first.to_str().unwrap(),
        "--port-controller-pak",
    ];
    let mount = format!("2={}", card.display());
    let plain_out = scratch.0.join("plain.mpk");
    let (output, plain) = run_json(
        &rom,
        &[
            &common[..],
            &[
                &mount,
                "--replay-trace",
                "--pak-out",
                &format!("2={}", plain_out.display()),
            ],
        ]
        .concat(),
    );
    assert!(output.status.success(), "{plain}");
    let written = std::fs::read(&plain_out).unwrap();
    assert_eq!(written[0], 0x00, "request 15 releases A");
    assert!(written[1..32].iter().all(|&byte| byte == 0));
    assert!(written[32..].iter().all(|&byte| byte == 0xff));
    let expected = serde_json::json!({
        "sha256": sha256_hex(&written),
        "changes": 7,
        "last_change": 16,
    });
    let unwritten = serde_json::json!({
        "sha256": sha256_hex(&[0xaa; PAK_BYTES]),
        "changes": 0,
        "last_change": null,
    });
    for (index, checkpoints) in ["1", "4"].into_iter().enumerate() {
        let out = scratch.0.join(format!("{index}.mpk"));
        let out_first = scratch.0.join(format!("{index}-first.mpk"));
        let (output, report) = rollback_json(
            &rom,
            &[
                &common[..],
                &[
                    &mount,
                    "--late",
                    "1=3",
                    "--checkpoint-every",
                    checkpoints,
                    "--pak-out",
                    &format!("2={}", out.display()),
                    "--pak-out",
                    &format!("1={}", out_first.display()),
                ],
            ]
            .concat(),
        );
        assert!(output.status.success(), "{report}");
        assert!(report["rollback"]["rollbacks"].as_u64().unwrap() > 0);
        assert_eq!(traces(&report), traces(&plain));
        let cards = &report["published"]["controller_paks"];
        assert_eq!(cards[0], unwritten, "{report}");
        assert_eq!(cards[1], expected, "{report}");
        assert_eq!(cards[2], Value::Null);
        assert_eq!(
            report["paks_written"],
            serde_json::json!([true, true, null, null])
        );
        assert!(std::fs::read(&out).unwrap() == written);
        assert!(std::fs::read(&out_first).unwrap() == [0xaa; PAK_BYTES]);
    }
    // The card files are copies: the session never writes them.
    assert!(std::fs::read(&card).unwrap() == [0xff; PAK_BYTES]);
    assert!(std::fs::read(&first).unwrap() == [0xaa; PAK_BYTES]);
    // A port has one Pak, and a card goes only to its own port's file.
    let extra = scratch.0.join("extra.mpk");
    let other = scratch.0.join("other.mpk");
    for refused in [
        vec!["--port-rumble-pak", "2"],
        vec!["--pak-out", &format!("3={}", extra.display())],
        vec![
            "--pak-out",
            &format!("2={}", extra.display()),
            "--pak-out",
            &format!("2={}", other.display()),
        ],
    ] {
        let (output, report) = rollback_json(
            &rom,
            &[&common[..], &[&mount, "--late", "1=3"], &refused[..]].concat(),
        );
        assert_eq!(output.status.code(), Some(1), "{refused:?}: {report}");
        assert_eq!(report["stage"], "input", "{refused:?}: {report}");
        assert!(!extra.exists() && !other.exists());
    }
}

#[test]
fn an_interrupted_session_resumes_from_its_confirmed_state() {
    let scratch = Scratch::new("rollback-resume");
    let rom = scratch.file("history.z64", &history_image(true));
    let input = scratch.file("history.script", history_script(32).as_bytes());
    let plain_save = scratch.0.join("plain.sav");
    let (output, plain) = run_json(
        &rom,
        &[
            "--fields",
            "32",
            "--input",
            input.to_str().unwrap(),
            "--replay-trace",
            "--save-out",
            plain_save.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{plain}");
    let plain_traces = traces(&plain);
    // The native engine runs again to the recovery point on its own.
    let engines: &[&[&str]] = if cfg!(feature = "native-cpu") {
        &[&[], &[], &["--engine", "native"]]
    } else {
        &[&[], &[]]
    };
    for (run, (checkpoints, engine)) in ["1", "4", "4"].into_iter().zip(engines).enumerate() {
        let common = [
            &[
                "--input",
                input.to_str().unwrap(),
                "--checkpoint-every",
                checkpoints,
            ],
            *engine,
        ]
        .concat();
        let recovery = scratch.0.join(format!("{run}.recovery"));
        let early_save = scratch.0.join(format!("{run}-early.sav"));
        // The connection drops after 16 requests: the late ports' last
        // entries never arrive.
        let (output, early) = rollback_json(
            &rom,
            &[
                &common[..],
                LAYOUTS[0],
                &[
                    "--fields",
                    "16",
                    "--interrupt",
                    "--recovery-out",
                    recovery.to_str().unwrap(),
                    "--save-out",
                    early_save.to_str().unwrap(),
                ],
            ]
            .concat(),
        );
        assert!(output.status.success(), "{early}");
        assert_eq!(early["complete"], false);
        assert_eq!(early["interrupted"], true);
        assert_eq!(early["recovery_written"], true);
        let resumed_after = early["published"]["requests"].as_u64().unwrap() as usize;
        // Port 4 is five requests late, so its last five are unconfirmed.
        assert_eq!(resumed_after, 11, "{early}");
        let confirmed: Vec<_> = early["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["confirmed"] == true)
            .collect();
        assert_eq!(confirmed, [[true; 11], [false; 11]].concat()[..16]);
        // The save published is the plain run's after those requests.
        let short_save = scratch.0.join("short.sav");
        let (output, short) = run_json(
            &rom,
            &[
                "--fields",
                "11",
                "--input",
                input.to_str().unwrap(),
                "--save-out",
                short_save.to_str().unwrap(),
            ],
        );
        assert!(output.status.success(), "{short}");
        assert!(std::fs::read(&early_save).unwrap() == std::fs::read(&short_save).unwrap());
        std::fs::remove_file(&short_save).unwrap();

        // The session continues from there with another lateness and ends
        // where the plain run does.
        let late_save = scratch.0.join(format!("{run}-late.sav"));
        let (output, late) = rollback_json(
            &rom,
            &[
                &common[..],
                LAYOUTS[1],
                &[
                    "--fields",
                    "32",
                    "--resume",
                    recovery.to_str().unwrap(),
                    "--save-out",
                    late_save.to_str().unwrap(),
                ],
            ]
            .concat(),
        );
        assert!(output.status.success(), "{late}");
        assert_eq!(late["complete"], true);
        assert_eq!(late["resumed_after"], 11);
        assert_eq!(late["fields"][0]["index"], 12);
        assert!(late["rollback"]["rollbacks"].as_u64().unwrap() > 0);
        assert_eq!(traces(&late), plain_traces[11..]);
        assert_eq!(late["published"]["requests"], 32);
        assert!(std::fs::read(&late_save).unwrap() == std::fs::read(&plain_save).unwrap());
    }

    // A recovery file restores only the machine it was written for, and
    // only before the requests that remain.
    let recovery = scratch.0.join("0.recovery");
    let resume = [
        "--input",
        input.to_str().unwrap(),
        "--late",
        "2=1",
        "--resume",
    ];
    let garbage = scratch.file(
        "garbage.recovery",
        b"pinch64-session-recovery 1\nrequests x\n",
    );
    for (extra, reason) in [
        (
            vec![
                recovery.to_str().unwrap(),
                "--fields",
                "32",
                "--expansion-pak",
            ],
            "another machine",
        ),
        (
            vec![recovery.to_str().unwrap(), "--fields", "11"],
            "--fields must be greater",
        ),
        (
            vec![garbage.to_str().unwrap(), "--fields", "32"],
            "not a Pinch64 session recovery file",
        ),
    ] {
        let (output, report) = rollback_json(&rom, &[&resume[..], &extra[..]].concat());
        assert_eq!(output.status.code(), Some(1), "{extra:?}: {report}");
        assert_eq!(report["stage"], "resume", "{extra:?}: {report}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(reason), "{extra:?}: {stderr}");
    }
}

#[test]
fn rsp_engines_must_match_when_peers_join() {
    let scratch = Scratch::new("rollback-rsp");
    let rom = scratch.file("history.z64", &history_image(false));
    let input = scratch.file("history.script", history_script(4).as_bytes());
    let contract = scratch.0.join("peer.contract");
    let session = |setting: Option<&str>, flag: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pinch64"));
        if let Some(value) = setting {
            command.env("PINCH64_NATIVE_RSP", value);
        } else {
            command.env_remove("PINCH64_NATIVE_RSP");
        }
        rollback_json_with(
            &mut command,
            &rom,
            &[
                "--fields",
                "4",
                "--late",
                "2=1",
                "--input",
                input.to_str().unwrap(),
                flag,
                contract.to_str().unwrap(),
            ],
        )
    };
    // A different workspace member can enable native RSP in the host.
    // The headless command must still respect its own feature selection.
    let requested = if cfg!(feature = "native-rsp") {
        "native"
    } else {
        "reference"
    };
    let default = if cfg!(target_arch = "x86_64") {
        requested
    } else {
        "reference"
    };
    for (mode, peer) in [("0", "reference"), ("1", requested)] {
        let (output, original) = session(Some(mode), "--contract-out");
        assert!(output.status.success(), "{original}");
        assert_eq!(original["complete"], true);
        let expected = traces(&original);
        assert_eq!(expected.len(), 4);
        let text = std::fs::read_to_string(&contract).unwrap();
        assert_eq!(text.lines().nth(6).unwrap(), format!("rsp {peer}"));

        for (setting, local) in [
            (Some("0"), "reference"),
            (Some("1"), requested),
            (None, default),
        ] {
            let (output, report) = session(setting, "--join");
            if local == peer {
                assert!(output.status.success(), "{report}");
                assert_eq!(report["complete"], true);
                assert_eq!(traces(&report), expected);
            } else {
                assert_eq!(output.status.code(), Some(1), "{report}");
                assert_eq!(report["stage"], "contract");
                let stderr = String::from_utf8_lossy(&output.stderr);
                let reason =
                    format!("another RSP engine: here `rsp {local}`, the peer `rsp {peer}`");
                assert!(stderr.contains(&reason), "{stderr}");
                assert_eq!(stderr.matches("\n- ").count(), 1, "{stderr}");
            }
        }
    }
}

#[test]
fn peers_join_only_when_they_would_boot_the_same_machine() {
    let scratch = Scratch::new("rollback-join");
    let original = with_sram(history_image(true));
    let rom = scratch.file("history.z64", &original);
    let script = history_script(4);
    let input = scratch.file("history.script", script.as_bytes());
    // Port 4 empty at the first request.
    let three = scratch.file(
        "three.script",
        script.replace("0 port 4 ", "1 port 4 ").as_bytes(),
    );
    let save = scratch.file("other.sav", &[0x5a; 0x8000]);
    // Two patch sets that give the same bytes, and one that gives others.
    let at = original.len() - 8;
    let mut detour = original.clone();
    detour[at] = 0x11;
    let to_22 = scratch.file("to-22.bps", &bps_replacing(&original, at, 0x22));
    let to_11 = scratch.file("to-11.bps", &bps_replacing(&original, at, 0x11));
    let back_to_22 = scratch.file("back.bps", &bps_replacing(&detour, at, 0x22));
    let path = |path: &Path| path.to_str().unwrap().to_owned();
    let contract = scratch.0.join("peer.contract");
    let session = |extra: &[&str], join: bool| {
        let mut args = vec!["--fields", "4", "--late", "2=1"];
        args.extend(extra);
        if !args.contains(&"--input") {
            args.extend(["--input", input.to_str().unwrap()]);
        }
        let flag = if join { "--join" } else { "--contract-out" };
        args.extend([flag, contract.to_str().unwrap()]);
        // This contract names both reference engines, independent of
        // the host's default or an override inherited by the test.
        rollback_json_with(
            Command::new(env!("CARGO_BIN_EXE_pinch64")).env("PINCH64_NATIVE_RSP", "0"),
            &rom,
            &args,
        )
    };

    let (output, report) = session(&[], false);
    assert!(output.status.success(), "{report}");
    let text = std::fs::read_to_string(&contract).unwrap();
    let (_, plain) = run_json(&rom, &["--fields", "1", "--input", input.to_str().unwrap()]);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "pinch64-session-contract 3");
    assert!(lines[2].starts_with("host ") && lines[2].len() == 5 + 64);
    assert_eq!(
        lines[3..7],
        [
            "render off",
            "renderer none",
            "cpu reference",
            "rsp reference"
        ]
    );
    assert_eq!(
        lines[8],
        format!("program {}", plain["cartridge_sha256"].as_str().unwrap())
    );
    assert_eq!(
        &lines[9..],
        [
            "patches none",
            "cheats none",
            "start boot",
            "ports 1 2 3 4",
            "timeline predict"
        ]
    );
    // When peers predict, lateness and the output format are each peer's own.
    let (output, report) = session(&["--late", "3=2"], true);
    assert!(output.status.success(), "{report}");
    let joined = Command::new(env!("CARGO_BIN_EXE_pinch64"))
        .env("PINCH64_NATIVE_RSP", "0")
        .args(["cartridge", "rollback", "--fields", "4", "--late", "4=3"])
        .args(["--input", input.to_str().unwrap()])
        .args(["--join", contract.to_str().unwrap()])
        .arg(&rom)
        .output()
        .unwrap();
    assert!(joined.status.success());

    let refused = |extra: &[&str], reasons: &[&str]| {
        let (output, report) = session(extra, true);
        assert_eq!(output.status.code(), Some(1), "{extra:?}: {report}");
        assert_eq!(report["stage"], "contract", "{extra:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("the peer would boot another machine"),
            "{stderr}"
        );
        for reason in reasons {
            assert!(stderr.contains(reason), "{extra:?}: {stderr}");
        }
        assert_eq!(stderr.matches("\n- ").count(), reasons.len(), "{stderr}");
    };
    refused(&["--expansion-pak"], &["other boot hardware or media"]);
    refused(&["--port-rumble-pak", "3"], &["`start boot port 3 rumble`"]);
    refused(&["--save", &path(&save)], &["`start boot save "]);
    refused(
        &["--input", &path(&three)],
        &["other connected controllers: here `ports 1 2 3`"],
    );
    refused(
        &["--patch", &path(&to_22)],
        &["another cartridge image", "other patches"],
    );
    // The header declares EEPROM instead of SRAM.
    let eeprom = scratch.file("eeprom.bps", &bps_replacing(&original, 0x3f, 0x10));
    refused(
        &["--patch", &path(&eeprom)],
        &[
            "the cartridge resolves to other hardware",
            "another cartridge image",
            "other patches",
        ],
    );
    // A delay session runs every entry late by the same agreed delay.
    refused(&["--delay"], &["another input timeline"]);
    let (output, report) = session(&["--delay"], false);
    assert!(output.status.success(), "{report}");
    refused(
        &["--delay", "--late", "3=2"],
        &["here `timeline delay 2`, the peer `timeline delay 1`"],
    );
    let (output, report) = session(&["--delay", "--late", "3=1"], true);
    assert!(output.status.success(), "{report}");
    let (output, report) = session(&[], false);
    assert!(output.status.success(), "{report}");

    // Peers agree on how the image was made as well as on its bytes.
    let (output, report) = session(&["--patch", &path(&to_22)], false);
    assert!(output.status.success(), "{report}");
    let (output, report) = session(&["--patch", &path(&to_22)], true);
    assert!(output.status.success(), "{report}");
    let (to_11, back_to_22) = (path(&to_11), path(&back_to_22));
    refused(
        &["--patch", &to_11, "--patch", &back_to_22],
        &["other patches"],
    );

    // Another build of the host code or of the renderer.
    let other_build = |key: &str| {
        let line = lines.iter().find(|line| line.starts_with(key)).unwrap();
        text.replace(*line, &format!("{key}{}", "0".repeat(64)))
    };
    std::fs::write(&contract, other_build("host ")).unwrap();
    refused(
        &[],
        &["another build of the host code that runs the session"],
    );
    std::fs::write(
        &contract,
        text.replace("renderer none", &format!("renderer {}", "0".repeat(64))),
    )
    .unwrap();
    refused(&[], &["another renderer build: here `renderer none`"]);
    if cfg!(feature = "rdp") {
        let (output, report) = session(&["--render"], false);
        assert!(output.status.success(), "{report}");
        let rendered = std::fs::read_to_string(&contract).unwrap();
        let rendered: Vec<&str> = rendered.lines().collect();
        assert_eq!(rendered[3], "render 1");
        let digest = rendered[4].strip_prefix("renderer ").unwrap();
        assert!(digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(rendered[..3], lines[..3]);
        refused(
            &[],
            &["another rendering setting", "another renderer build"],
        );
    }

    // A contract must be one, whole.
    std::fs::write(&contract, text.replace("timeline predict\n", "")).unwrap();
    let (output, _) = session(&[], true);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("expected a `timeline` line"));
}

/// Poll continuously and, after each poll, add port 2's high button byte
/// to a sum in a loop that runs 1024 times plus port 1's high button byte,
/// so generated code runs input-dependent work; then store the sum to
/// RDRAM and the framebuffer.
#[cfg(feature = "native-cpu")]
fn input_loop_image() -> Vec<u8> {
    let mut code = poll_four_ports();
    code.extend(video());
    let top = code.len();
    code.extend(poll_four_ports());
    code.extend([
        0x3c0c_a000,                // t4 = uncached RDRAM
        0x918e_0000 | (REPLY + 3),  // t6 = port 1's high button byte
        0x918f_0000 | (REPLY + 10), // t7 = port 2's high button byte
        0x25c9_0400,                // t1 = t6 + 1024
        0x014f_5021,                // loop: t2 += t7
        0x2529_ffff,                //       t1 -= 1
        0x1520_fffd,                //       bne t1, zero, loop
        0,
        0xad8a_0000 | DIGEST, // store the sum
        0x314e_0ffc,          // t6 = sum & 0xffc
        0x3c0f_a010,          // t7 = uncached FB
        0x01ee_7821,          // t7 += t6
        0xadea_0000,          // sw t2, 0(t7)
    ]);
    let back = top as i32 - code.len() as i32 - 1;
    code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    image(&code, &poll_frame())
}

#[cfg(feature = "native-cpu")]
#[test]
fn a_native_cpu_rollback_session_reports_the_reference_runs_trace() {
    let scratch = Scratch::new("rollback-native");
    let rom = scratch.file("loop.z64", &input_loop_image());
    let input = scratch.file("history.script", history_script(16).as_bytes());
    let common = ["--fields", "16", "--input", input.to_str().unwrap()];
    // The independent expectation: the reference engine without rollback.
    let (output, plain) = run_json(&rom, &[&common[..], &["--replay-trace"]].concat());
    assert!(output.status.success(), "{plain}");
    for late in [LAYOUTS[2], LAYOUTS[3]] {
        let (output, report) =
            rollback_json(&rom, &[&common[..], late, &["--engine", "native"]].concat());
        assert!(output.status.success(), "{late:?}: {report}");
        assert_eq!(report["engine"], "native");
        assert_eq!(traces(&report), traces(&plain), "{late:?}");
        assert_eq!(report["published"]["audio"], plain["audio"], "{late:?}");
        let native = &report["native_cpu"];
        assert_eq!(
            native["restarts"], report["rollback"]["rollbacks"],
            "{report}"
        );
        assert!(native["restarts"].as_u64().unwrap() > 0, "{report}");
        assert!(native["reused_retired"].is_u64(), "{report}");
        // Generated code also runs the replays: a delay session of the
        // same layout runs each request once and never restores.
        let (output, delayed) = rollback_json(
            &rom,
            &[&common[..], late, &["--engine", "native", "--delay"]].concat(),
        );
        assert!(output.status.success(), "{delayed}");
        let once = delayed["native_cpu"]["retired"].as_u64().unwrap();
        assert!(once > 0, "{delayed}");
        assert!(
            native["retired"].as_u64().unwrap() > once * 3 / 2,
            "{report}\n{delayed}"
        );
    }
    let (output, report) = rollback_json(&rom, &[&common[..], LAYOUTS[2]].concat());
    assert!(output.status.success(), "{report}");
    assert_eq!(report["engine"], "reference");
    assert_eq!(report["native_cpu"], Value::Null);
}

/// A rendered session's recovery point carries the RDP state its lists
/// leave: each list fills its row in the colour the previous one left, so
/// the resumed session's pictures continue the plain run's only if the
/// recovery file's machine rebuilds the renderer with it.
#[cfg(feature = "rdp")]
#[test]
fn an_interrupted_rendered_session_resumes_from_its_confirmed_state() {
    let scratch = Scratch::new("rollback-resume-rendered");
    let rom = scratch.file("rectangle.z64", &input_rectangle_image(false));
    let input = scratch.file("history.script", history_script(24).as_bytes());
    let input = input.to_str().unwrap();
    let (output, plain) = run_json(
        &rom,
        &[
            "--fields",
            "24",
            "--render",
            "--input",
            input,
            "--replay-trace",
        ],
    );
    assert!(output.status.success(), "{plain}");
    let plain_traces = traces(&plain);
    // Spacing 3 keeps no checkpoint at the recovery point, so recovery
    // reruns confirmed requests on the renderer. Replayed fields' pictures
    // check the rebuilt renderer at once; without them, later pictures do.
    for (checkpoints, pictures) in [("1", true), ("3", true), ("1", false)] {
        let recovery = scratch.0.join(format!("{checkpoints}-{pictures}.recovery"));
        let common = [
            &[
                "--render",
                "--input",
                input,
                "--checkpoint-every",
                checkpoints,
            ][..],
            if pictures {
                &["--replay-pictures"][..]
            } else {
                &[]
            },
        ]
        .concat();
        let shown = |report: &Value, plain: &[String]| {
            if pictures {
                plain.to_vec()
            } else {
                without_replayed_pictures(report, plain)
            }
        };
        let (output, early) = rollback_json(
            &rom,
            &[
                &common[..],
                &["--late", "2=4", "--fields", "12", "--interrupt"],
                &["--recovery-out", recovery.to_str().unwrap()],
            ]
            .concat(),
        );
        assert!(output.status.success(), "{early}");
        assert_eq!(early["complete"], false);
        assert_eq!(early["interrupted"], true);
        assert_eq!(early["recovery_written"], true);
        // Port 2 is four requests late, so its last four are unconfirmed.
        assert_eq!(early["published"]["requests"], 8, "{early}");
        assert_eq!(traces(&early)[..8], shown(&early, &plain_traces)[..8]);
        let confirmed: Vec<_> = early["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["confirmed"] == true)
            .collect();
        assert_eq!(confirmed, [&[true; 8][..], &[false; 4]].concat());
        // The first layout predicts the first resumed request right, so its
        // picture comes from the renderer the recovery file rebuilt; in the
        // second a misprediction repairs it at once.
        let layouts = [&["--late", "2=1"][..], &["--late", "1=1", "--late", "2=2"]];
        for (layout, late) in layouts.into_iter().enumerate() {
            let (output, resumed) = rollback_json(
                &rom,
                &[
                    &common[..],
                    late,
                    &["--fields", "24", "--resume", recovery.to_str().unwrap()],
                ]
                .concat(),
            );
            assert!(output.status.success(), "{late:?}: {resumed}");
            assert_eq!(resumed["complete"], true);
            assert_eq!(resumed["resumed_after"], 8);
            assert_eq!(resumed["fields"][0]["index"], 9);
            assert_eq!(resumed["published"]["requests"], 24);
            assert!(resumed["rollback"]["rollbacks"].as_u64().unwrap() > 0);
            let expected = shown(&resumed, &plain_traces[8..]);
            assert_eq!(traces(&resumed), expected, "{checkpoints} {late:?}");
            // The first layout's right predictions keep their pictures,
            // which follow replays or the rebuilt renderer.
            assert!(
                layout > 0
                    || expected
                        .iter()
                        .any(|line| line.split(' ').nth(2) != Some("-")),
                "{checkpoints} {late:?}"
            );
        }
    }
    // The recovery checkpoint follows the session's replays. Whether they
    // waited for their pictures leaves the machine and renderer continuation
    // the same.
    assert_eq!(
        std::fs::read(scratch.0.join("1-true.recovery")).unwrap(),
        std::fs::read(scratch.0.join("1-false.recovery")).unwrap()
    );
    // The rendering setting is part of the contract a resume checks.
    let recovery = scratch.0.join("1-true.recovery");
    let (output, report) = rollback_json(
        &rom,
        &["--input", input, "--late", "2=1", "--fields", "24"]
            .into_iter()
            .chain(["--resume", recovery.to_str().unwrap()])
            .collect::<Vec<_>>(),
    );
    assert_eq!(output.status.code(), Some(1), "{report}");
    assert_eq!(report["stage"], "resume");
    assert!(String::from_utf8_lossy(&output.stderr).contains("another rendering setting"));
}

/// Generated code computes the RDP's input, so a restore must take back
/// both the renderer's predicted state and the native engine's timeline.
#[cfg(all(feature = "native-cpu", feature = "rdp"))]
#[test]
fn a_rendered_native_cpu_rollback_session_reports_the_reference_runs_pictures() {
    let scratch = Scratch::new("rollback-native-rendered");
    let rom = scratch.file("rectangle.z64", &input_rectangle_image(true));
    let input = scratch.file("history.script", history_script(12).as_bytes());
    let common = [
        "--fields",
        "12",
        "--render",
        "--input",
        input.to_str().unwrap(),
    ];
    // The independent expectation: the reference engine without rollback.
    let (output, plain) = run_json(&rom, &[&common[..], &["--replay-trace"]].concat());
    assert!(output.status.success(), "{plain}");
    let expected = traces(&plain);
    for late in [LAYOUTS[0], LAYOUTS[2]] {
        let native = [&common[..], late, &["--engine", "native"]].concat();
        // Without replayed fields' pictures, the rest of the trace matches.
        let (output, report) = rollback_json(&rom, &native);
        assert!(output.status.success(), "{late:?}: {report}");
        assert_eq!(
            traces(&report),
            without_replayed_pictures(&report, &expected),
            "{late:?}"
        );
        let (output, report) = rollback_json(&rom, &[&native[..], &["--replay-pictures"]].concat());
        assert!(output.status.success(), "{late:?}: {report}");
        assert_eq!(report["complete"], true, "{late:?}");
        assert_eq!(report["engine"], "native");
        assert_eq!(traces(&report), expected, "{late:?}");
        assert_eq!(report["published"]["audio"], plain["audio"], "{late:?}");
        let native = &report["native_cpu"];
        assert!(
            report["rollback"]["rollbacks"].as_u64().unwrap() > 0,
            "{report}"
        );
        assert_eq!(
            native["restarts"], report["rollback"]["rollbacks"],
            "{report}"
        );
        assert!(native["retired"].as_u64().unwrap() > 0, "{report}");
    }
}

#[test]
fn the_trace_shows_where_another_confirmed_input_diverges() {
    let scratch = Scratch::new("rollback-divergence");
    let rom = scratch.file("history.z64", &history_image(false));
    let script = history_script(20);
    let input = scratch.file("history.script", script.as_bytes());
    // Another confirmed entry for port 3 at request 10 only.
    let other = script.replace("10 port 3 0x2000 -11 9\n", "10 port 3 0x0001 -11 9\n");
    assert_ne!(other, script);
    let other = scratch.file("other.script", other.as_bytes());
    let late = ["--late", "3=4", "--fields", "20"];
    let (output, report) = rollback_json(
        &rom,
        &[&late[..], &["--input", input.to_str().unwrap()]].concat(),
    );
    assert!(output.status.success(), "{report}");
    let (output, other) = rollback_json(
        &rom,
        &[&late[..], &["--input", other.to_str().unwrap()]].concat(),
    );
    assert!(output.status.success(), "{other}");
    let (report, other) = (traces(&report), traces(&other));
    let first = (0..20).find(|&index| report[index] != other[index]);
    assert_eq!(first, Some(10));
}

#[test]
fn a_rollback_session_refuses_what_it_cannot_predict() {
    let scratch = Scratch::new("rollback-refusals");
    let rom = scratch.file("history.z64", &history_image(false));
    let input = scratch.file("history.script", history_script(10).as_bytes());
    // Port 2 unplugs at request 7, after its other entries for that request.
    let unplugged = history_script(10).replace("8 0x0000", "7 port 2 none\n8 0x0000");
    let unplugged = scratch.file("unplugged.script", unplugged.as_bytes());
    let rom_path = rom.to_str().unwrap();
    for (extra, code, reason) in [
        (
            vec!["--input", input.to_str().unwrap(), "--late", "5=1"],
            2,
            "expected 1 to 4",
        ),
        (
            vec!["--input", input.to_str().unwrap(), "--late", "2=16"],
            2,
            "expected 1 to 15",
        ),
        (vec!["--input", input.to_str().unwrap()], 2, "--late"),
        (
            vec![
                "--input",
                input.to_str().unwrap(),
                "--late",
                "1=1",
                "--delay",
                "--checkpoint-every",
                "2",
            ],
            2,
            "--checkpoint-every",
        ),
        (
            vec![
                "--input",
                input.to_str().unwrap(),
                "--late",
                "2=1",
                "--late",
                "2=3",
            ],
            1,
            "port 2 is given twice",
        ),
        (
            vec![
                "--input",
                input.to_str().unwrap(),
                "--late",
                "1=1",
                "--port-rumble-pak",
                "2",
                "--port-rumble-pak",
                "2",
            ],
            1,
            "--port-rumble-pak: port 2 is given twice",
        ),
        (
            vec!["--input", unplugged.to_str().unwrap(), "--late", "2=1"],
            1,
            "port 2 is late, so it must stay connected",
        ),
    ] {
        let output = pinch64(
            &[
                &["cartridge", "rollback", "--fields", "10"][..],
                &extra,
                &[rom_path],
            ]
            .concat(),
        );
        assert_eq!(output.status.code(), Some(code), "{reason}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(reason), "{reason}: {stderr}");
    }
}

/// Write the history guest and a 240-field script into the directory named
/// by `GGRS_TRIAL_INPUTS`, as inputs for the GGRS trial in
/// `tools/ggrs-trial`. Run it on request only:
/// `GGRS_TRIAL_INPUTS=DIR cargo test -p pinch64-headless --test cartridge_run
/// writes_the_ggrs_trial_inputs -- --ignored`.
#[test]
#[ignore = "writes trial inputs on request"]
fn writes_the_ggrs_trial_inputs() {
    let directory =
        std::env::var_os("GGRS_TRIAL_INPUTS").expect("GGRS_TRIAL_INPUTS names a directory");
    let directory = Path::new(&directory);
    std::fs::create_dir_all(directory).unwrap();
    std::fs::write(directory.join("history.z64"), history_image(false)).unwrap();
    std::fs::write(directory.join("history.script"), history_script(240)).unwrap();
}
