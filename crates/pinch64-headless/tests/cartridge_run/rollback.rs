// SPDX-License-Identifier: GPL-3.0-or-later

//! `pinch64 cartridge rollback` against plain `cartridge run` of the same
//! confirmed script. The plain run is the independent expectation: a
//! correct rollback session reports its replay trace exactly, whatever it
//! predicted on the way.

use super::*;

/// Where the guest keeps its running digest of every poll reply.
const DIGEST: u32 = 0xb80;

/// Poll all four ports continuously. After each poll, fold the 28 reply
/// bytes into a rotating sum at `DIGEST`, store the sum into the
/// framebuffer at an offset it picks, and queue the replies and the sum as
/// audio whenever AI has room, so that RDRAM, the picture and the sound
/// all depend on the whole input history.
fn history_image() -> Vec<u8> {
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
        0x3c08_a450,          // t0 = AI
        0x8d09_000c,          // t1 = AI_STATUS
        0x0520_0007,          // bltz t1 (full), past the queue
        0,
    ]);
    code.extend(store(0x00, REPLY)); // AI_DRAM_ADDR: replies, then the sum
    code.extend(store(0x04, 0x48)); // AI_LEN queues 18 frames
    let back = top as i32 - code.len() as i32 - 1;
    code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    image(&code, &poll_frame())
}

/// Four connected ports whose states change at different rates, so that
/// repeating a late port's last state mispredicts often.
fn history_script(fields: u32) -> String {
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
    let output = Command::new(env!("CARGO_BIN_EXE_pinch64"))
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

fn traces(report: &Value) -> Vec<String> {
    report["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["replay_trace"].as_str().unwrap().to_owned())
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
    for &late in layouts {
        let (output, report) = rollback_json(&rom, &[&common[..], late].concat());
        assert!(output.status.success(), "{late:?}: {report}");
        assert_eq!(report["complete"], true, "{late:?}");
        assert_eq!(report["halt"], Value::Null, "{late:?}");
        assert_eq!(traces(&report), expected, "{late:?}");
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
    let rom = scratch.file("history.z64", &history_image());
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
    check_layouts("rollback", &history_image(), 16, &[], &LAYOUTS);
}

#[cfg(feature = "rdp")]
#[test]
fn a_rendered_rollback_session_reports_the_plain_runs_pictures() {
    check_layouts(
        "rollback-rendered",
        &history_image(),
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
}

/// Poll continuously, and halt on an unsupported load when port 1's low
/// button byte is 0x01 while port 2 holds 0x1000.
fn halt_image() -> Vec<u8> {
    let mut code = poll_four_ports();
    code.extend(video());
    let top = code.len();
    code.extend(poll_four_ports());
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
    image(&code, &poll_frame())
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
    let common = ["--fields", "8", "--input", input.to_str().unwrap()];
    let (output, plain) = run_json(&rom, &[&common[..], &["--replay-trace"]].concat());
    assert!(output.status.success(), "{plain}");
    let (output, report) = rollback_json(&rom, &[&common[..], &["--late", "2=2"]].concat());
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

    // With port 2 local and an empty port 4 late, nothing is predicted:
    // the session halts where the plain run does, and not speculatively.
    let script = "0 0x0000 0 0\n0 port 2 0x0000 0 0\n5 0x0001 0 0\n5 port 2 0x1000 0 0\nend 8\n";
    let input = scratch.file("halt-known.script", script.as_bytes());
    let common = ["--fields", "8", "--input", input.to_str().unwrap()];
    let (output, plain) = run_json(&rom, &[&common[..], &["--replay-trace"]].concat());
    assert_eq!(output.status.code(), Some(1), "{plain}");
    let (output, report) = rollback_json(&rom, &[&common[..], &["--late", "4=2"]].concat());
    assert_eq!(output.status.code(), Some(1), "{report}");
    assert_eq!(report["halt"]["speculative"], false, "{report}");
    assert_eq!(traces(&report), traces(&plain));
    assert!(
        report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .all(|field| field["confirmed"] == true)
    );
}

#[test]
fn the_trace_shows_where_another_confirmed_input_diverges() {
    let scratch = Scratch::new("rollback-divergence");
    let rom = scratch.file("history.z64", &history_image());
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
    let rom = scratch.file("history.z64", &history_image());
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
                "2=1",
                "--late",
                "2=3",
            ],
            1,
            "port 2 is given twice",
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
