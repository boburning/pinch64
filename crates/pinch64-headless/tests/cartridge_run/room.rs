// SPDX-License-Identifier: GPL-3.0-or-later

//! `pinch64 cartridge room`: two processes over loopback against one plain
//! `cartridge run` of the script both players' controllers make together,
//! which is the independent expectation.

use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use super::rollback::{delayed_script, history_image, history_script, traces};
use super::*;

/// `script` with only `ports` kept. Every other port holds one odd state
/// throughout, which must not reach either machine.
fn player_script(script: &str, ports: &[u32]) -> String {
    let mut own = String::new();
    for port in (1..=4).filter(|port| !ports.contains(port)) {
        own.push_str(&match port {
            1 => String::from("0 0xffcf 77 77\n"),
            _ => format!("0 port {port} 0xffcf 77 77\n"),
        });
    }
    for line in script.lines() {
        let mut words = line.split(' ').skip(1);
        let port = match words.next() {
            Some("port") => words.next().unwrap().parse().unwrap(),
            _ => 1,
        };
        if line.starts_with("end") || ports.contains(&port) {
            own.push_str(line);
            own.push('\n');
        }
    }
    own
}

struct Game<'a> {
    scratch: &'a Scratch,
    rom: &'a Path,
    name: &'a str,
}

impl Game<'_> {
    fn spawn(&self, arguments: &[&str], rom: &Path) -> Child {
        Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(["cartridge", "room", "--format", "json"])
            .args(arguments)
            .arg(rom)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    /// Run a host with `host` and, once it wrote its invitation, a guest
    /// with `guest`.
    fn play(&self, host: &[&str], guest: &[&str], guest_rom: &Path) -> [(Output, Value); 2] {
        let invite = self.scratch.0.join(format!("{}.invite", self.name));
        let invite = invite.to_str().unwrap();
        let address = ["--host", "127.0.0.1:0", "--invite-out", invite];
        let host = self.spawn(&[&address, host].concat(), self.rom);
        let begun = Instant::now();
        while !std::fs::read(invite).is_ok_and(|text| text.ends_with(b"\n")) {
            assert!(begun.elapsed() < Duration::from_secs(60), "no invitation");
            std::thread::sleep(Duration::from_millis(10));
        }
        let guest = self.spawn(&[&["--join", invite], guest].concat(), guest_rom);
        [host, guest].map(|player| {
            let output = player.wait_with_output().unwrap();
            let report = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
                panic!(
                    "no JSON ({error}); stderr: {}",
                    String::from_utf8_lossy(&output.stderr)
                )
            });
            (output, report)
        })
    }
}

/// The trace of a plain run of `script`.
fn plain(scratch: &Scratch, rom: &Path, script: &str, fields: u32, extra: &[&str]) -> Vec<String> {
    let input = scratch.file("plain.script", script.as_bytes());
    let fields = fields.to_string();
    let common = [
        "--fields",
        &fields,
        "--input",
        input.to_str().unwrap(),
        "--replay-trace",
    ];
    let (output, report) = run_json(rom, &[&common[..], extra].concat());
    assert!(output.status.success(), "{report}");
    traces(&report)
}

#[test]
fn both_players_run_the_plain_runs_machine() {
    let scratch = Scratch::new("room-plays");
    let rom = scratch.file("history.z64", &history_image(false));
    let script = history_script(16);
    for (name, delay, ours, theirs, engine) in [
        ("even", 2, &[1, 3][..], &[2, 4][..], &[][..]),
        ("one", 1, &[4], &[1, 2, 3], &[]),
        ("late", 15, &[1, 2, 3], &[4], &[]),
        ("fast", 2, &[1, 3], &[2, 4], &["--fast"]),
    ] {
        let delayed = delayed_script(&script, delay, 16);
        let expected = plain(&scratch, &rom, &delayed, 16, engine);
        let host = scratch.file("host.script", player_script(&script, ours).as_bytes());
        let guest = scratch.file("guest.script", player_script(&script, theirs).as_bytes());
        let delay = delay.to_string();
        let mut options = vec![
            "--delay",
            &delay,
            "--fields",
            "16",
            "--input",
            host.to_str().unwrap(),
        ];
        let ports: Vec<String> = theirs.iter().map(u32::to_string).collect();
        for port in &ports {
            options.extend(["--guest-port", port]);
        }
        options.extend(engine);
        let game = Game {
            scratch: &scratch,
            rom: &rom,
            name,
        };
        let guest = ["--fields", "16", "--input", guest.to_str().unwrap()];
        let players = game.play(&options, &[&guest, engine].concat(), &rom);
        for ((output, report), (role, ports)) in
            players.iter().zip([("host", ours), ("guest", theirs)])
        {
            assert!(output.status.success(), "{name} {role}: {report}");
            assert_eq!(report["complete"], true);
            assert_eq!(report["role"], role);
            let timing = ["exact", "fast"][engine.len()];
            assert_eq!(report["timing"]["requested"]["name"], timing);
            let running = ["reference", "fast"][engine.len()];
            assert_eq!(report["engine"], running);
            assert_eq!(report["ports"], serde_json::json!(ports));
            assert_eq!(report["other_player"]["rests_from"], Value::Null);
            assert_eq!(traces(report), expected, "{name} {role}");
        }
    }
}

/// The guest's RDP input comes from both players' buttons.
#[cfg(feature = "rdp")]
#[test]
fn both_players_render_the_plain_runs_pictures() {
    let scratch = Scratch::new("room-renders");
    let rom = scratch.file("rectangle.z64", &super::rollback::input_rectangle_image());
    let script = history_script(12);
    let expected = plain(
        &scratch,
        &rom,
        &delayed_script(&script, 2, 12),
        12,
        &["--render"],
    );
    let host = scratch.file("host.script", player_script(&script, &[1, 3]).as_bytes());
    let guest = scratch.file("guest.script", player_script(&script, &[2, 4]).as_bytes());
    let game = Game {
        scratch: &scratch,
        rom: &rom,
        name: "renders",
    };
    let common = ["--render", "--fields", "12", "--input"];
    let ports = ["--delay", "2", "--guest-port", "2", "--guest-port", "4"];
    let players = game.play(
        &[&ports[..], &common, &[host.to_str().unwrap()]].concat(),
        &[&common[..], &[guest.to_str().unwrap()]].concat(),
        &rom,
    );
    for (output, report) in players {
        assert!(output.status.success(), "{report}");
        assert_eq!(traces(&report), expected);
    }
}

#[test]
fn the_host_goes_on_with_a_departed_guests_ports_at_rest() {
    let scratch = Scratch::new("room-departs");
    let rom = scratch.file("history.z64", &history_image(false));
    let script = history_script(16);
    // The guest runs 6 requests, so its entries 0 to 5 apply at requests 2
    // to 7.
    let mut merged = delayed_script(&script, 2, 16);
    merged = merged
        .lines()
        .filter(|line| {
            let mut words = line.split(' ');
            let request: u32 = words.next().unwrap().parse().unwrap_or(0);
            let guests = matches!(
                (words.next(), words.next()),
                (Some("port"), Some("2" | "4"))
            );
            !guests || request < 8
        })
        .map(|line| format!("{line}\n"))
        .collect();
    let end = format!("end {}\n", 16);
    merged = merged.replace(
        &end,
        &format!("8 port 2 0x0000 0 0\n8 port 4 0x0000 0 0\n{end}"),
    );
    // A script's lines are in request order.
    let mut lines: Vec<&str> = merged.lines().collect();
    lines.sort_by_key(|line| line.split(' ').next().unwrap().parse().unwrap_or(u32::MAX));
    let expected = plain(&scratch, &rom, &(lines.join("\n") + "\n"), 16, &[]);
    let host = scratch.file("host.script", player_script(&script, &[1, 3]).as_bytes());
    let guest = scratch.file("guest.script", player_script(&script, &[2, 4]).as_bytes());
    let game = Game {
        scratch: &scratch,
        rom: &rom,
        name: "departs",
    };
    let [(output, host), (left, guest)] = game.play(
        &[
            "--delay",
            "2",
            "--guest-port",
            "2",
            "--guest-port",
            "4",
            "--fields",
            "16",
            "--input",
            host.to_str().unwrap(),
        ],
        &["--fields", "6", "--input", guest.to_str().unwrap()],
        &rom,
    );
    assert!(left.status.success(), "{guest}");
    assert!(output.status.success(), "{host}");
    assert_eq!(traces(&guest), expected[..6]);
    assert_eq!(traces(&host), expected);
    let other = serde_json::json!({"departed": "left", "rests_from": 9});
    assert_eq!(host["other_player"], other);
}

#[test]
fn players_who_would_boot_other_machines_do_not_start() {
    let scratch = Scratch::new("room-refuses");
    let rom = scratch.file("history.z64", &history_image(false));
    let other = scratch.file("other.z64", &history_image(true));
    let script = scratch.file("both.script", history_script(4).as_bytes());
    let common = ["--fields", "4", "--input", script.to_str().unwrap()];
    let host = [&["--delay", "2", "--guest-port", "2"], &common[..]].concat();
    for (name, guest_rom, extra, why) in [
        ("program", &other, &[][..], "another cartridge image"),
        ("memory", &rom, &["--expansion-pak"], "other boot hardware"),
        ("timing", &rom, &["--fast"], "another guest timing"),
    ] {
        let game = Game {
            scratch: &scratch,
            rom: &rom,
            name,
        };
        for (output, report) in game.play(&host, &[&common[..], extra].concat(), guest_rom) {
            assert!(!output.status.success());
            assert_eq!(report["format"], "pinch64-cartridge-startup");
            assert_eq!(report["stage"], "room");
            assert_eq!(report["requests_attempted"], 0);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(why), "{name}: {stderr}");
        }
    }
}

#[test]
fn a_player_needs_its_own_controllers_and_somebody_to_play_with() {
    let scratch = Scratch::new("room-alone");
    let rom = scratch.file("history.z64", &history_image(false));
    let script = scratch.file("both.script", history_script(4).as_bytes());
    let gap = scratch.file(
        "gap.script",
        b"0 0x0 0 0\n0 port 2 0x0 0 0\n1 none\nend 4\n",
    );
    let invite = scratch.0.join("alone.invite");
    let host = |address: &str, input: &Path, port: &str| {
        let _ = std::fs::remove_file(&invite);
        let output = pinch64(&[
            "cartridge",
            "room",
            "--host",
            address,
            "--invite-out",
            invite.to_str().unwrap(),
            "--delay",
            "2",
            "--guest-port",
            port,
            "--fields",
            "4",
            "--input",
            input.to_str().unwrap(),
            "--wait",
            "1",
            rom.to_str().unwrap(),
        ]);
        assert!(!output.status.success());
        String::from_utf8(output.stderr).unwrap()
    };
    let stderr = host("127.0.0.1:0", &script, "2");
    assert!(
        stderr.contains("nobody joined within 1 seconds"),
        "{stderr}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&invite).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let stderr = host("127.0.0.1:0", &gap, "2");
    assert!(stderr.contains("request 1 has no controller"), "{stderr}");
    let stderr = host("127.0.0.1:0", &gap, "3");
    assert!(!invite.exists(), "{stderr}");
    let stderr = host("0.0.0.0:0", &script, "2");
    assert!(stderr.contains("one of this computer's"), "{stderr}");
    // An invitation to nobody.
    let text = "pinch64-room/2/127.0.0.1:9/";
    let bad = scratch.file("bad.invite", text.as_bytes());
    let output = pinch64(&[
        "cartridge",
        "room",
        "--join",
        bad.to_str().unwrap(),
        "--fields",
        "4",
        "--input",
        script.to_str().unwrap(),
        rom.to_str().unwrap(),
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("not an invitation") && !stderr.contains(text));
}
