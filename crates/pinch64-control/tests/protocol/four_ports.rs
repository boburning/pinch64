// SPDX-License-Identifier: GPL-3.0-or-later

//! Drive the unmodified runner and its child supervision. A local peer
//! supplies protocol replies, while a stand-in desktop owns the startup
//! report, lifetime and endpoint. No SDL build or device is needed.

#[path = "../../../pinch64-desktop/tests/support/mod.rs"]
mod support;

use super::peer::Peer;
use super::*;
use sha2::{Digest, Sha256};
use std::{net::TcpListener, path::Path};
use std::{os::unix::fs::PermissionsExt, path::PathBuf};

const DESKTOP: &str = r#"#!/bin/sh
set -eu
test "$1" = "--cartridge" && test "$2" = "--control"
test "$PWD" = "$HOME" && test "$HOME" = "$XDG_CONFIG_HOME"
test "$SDL_VIDEO_DRIVER:$SDL_AUDIO_DRIVER:$SDL_RENDER_DRIVER" = offscreen:dummy:software
test "$SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT" = 0x0000/0x0000
echo "$$" > "$FIXTURE/pid"
if test "$MODE" = startup; then exec sleep 25; fi
if test "$MODE" = init-error; then
  echo '{"format":"pinch64-desktop-startup","version":1,"outcome":"error","stage":"video","requests_attempted":0}'
  exit 3
fi
echo "$3" > "$FIXTURE/endpoint"
printf '{"address":"%s","token":"synthetic","protocol":1,"pid":%s}\n' "$ADDRESS" "$$" > "$3"
echo '{"format":"pinch64-desktop-startup","version":1,"outcome":"ready","stage":"control","requests_attempted":0}'
case "$MODE" in session|wrong-id|exit|failed-quit-stall) exec sleep 25 ;; esac
while test -f "$3"; do sleep 0.01; done
if test "$MODE" = failed-quit; then sleep 0.15; exit 23; fi
"#;

fn cartridge(cold: bool) -> Vec<u8> {
    if cold {
        support::probe::probe_with_prefix(support::count_sram(0xc00), false, false, 0)
    } else {
        support::probe::probe(false, false)
    }
}

fn script(path: PathBuf, source: &str) -> Result<()> {
    fs::write(&path, source)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

fn run(mode: &'static str, cold: bool, mismatch: bool) -> Result<Value> {
    let dir = tempfile::tempdir()?;
    let bin = dir.path().canonicalize()?;
    fs::create_dir(bin.join("examples"))?;
    script(bin.join("pinch64-desktop"), DESKTOP)?;
    let probe = if cold {
        r#"test "$1" = --count-sram"#
    } else {
        r#"test "$#" = 0"#
    };
    script(
        bin.join("examples/four-port-probe"),
        &format!("#!/bin/sh\nset -eu\n{probe}\nexec cat \"$FIXTURE/probe\"\n"),
    )?;
    let rom = cartridge(cold);
    let sha = hex::encode(Sha256::digest(&rom));
    fs::write(bin.join("probe"), rom)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let mut command = Command::new(CLI);
    command
        .args(["four-ports", "--timeout", "2", "--bin-dir"])
        .arg(&bin)
        .env("TMPDIR", &bin)
        .env("FIXTURE", &bin)
        .env("MODE", mode)
        .env("ADDRESS", listener.local_addr()?.to_string());
    if cold {
        command.arg("--cold-return");
    }
    if mismatch {
        command.arg("--mismatch");
    }

    let path = bin.join("endpoint");
    let server = thread::spawn(move || -> Result<()> {
        if matches!(mode, "startup" | "init-error") {
            return Ok(());
        }
        for boot in 0..=usize::from(cold) {
            let mut peer = Peer::accept(&listener)?;
            let endpoint = PathBuf::from(fs::read_to_string(&path)?.trim());
            let directory = endpoint.ancestors().nth(if cold { 2 } else { 1 }).unwrap();
            assert_eq!(fs::metadata(directory)?.permissions().mode() & 0o077, 0);
            let save = cold.then(|| directory.join("counter.sav"));
            exercise(&mut peer, &sha, mode, boot, save.as_deref())?;
            if !matches!(
                mode,
                "session" | "wrong-id" | "exit" | "failed-quit-stall" | "no-quit" | "false-quit"
            ) {
                fs::remove_file(endpoint)?;
            }
            if mode != "pass" {
                break;
            }
        }
        Ok(())
    });
    let start = Instant::now();
    let output = command.output()?;
    server.join().unwrap()?;
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "a stalled desktop escaped its deadline"
    );
    let report: Value =
        serde_json::from_slice(&output.stdout).with_context(|| format!("{output:?}"))?;
    let expected_code = i32::from(mode != "pass" || mismatch);
    assert_eq!(output.status.code(), Some(expected_code), "{report}");
    assert_eq!(
        fs::read_dir(&bin)?
            .filter_map(Result::ok)
            .filter(|e| e.file_type().unwrap().is_dir() && e.file_name() != "examples")
            .count(),
        0,
        "leaked private profile"
    );
    #[cfg(target_os = "linux")]
    {
        use rustix::process::{Pid, test_kill_process};
        let pid = fs::read_to_string(bin.join("pid"))?.trim().parse()?;
        assert_eq!(
            test_kill_process(Pid::from_raw(pid).unwrap()),
            Err(rustix::io::Errno::SRCH),
            "desktop not reaped"
        );
    }
    Ok(report)
}

fn exercise(
    peer: &mut Peer,
    sha: &str,
    mode: &str,
    boot: usize,
    save: Option<&Path>,
) -> Result<()> {
    let session = format!("session-{boot}");
    let mut hello = json!({"protocol":1,"session":session,"engine":"reference","renderer":null,"field":0,"timeline":0,
        "cartridge":sha,"controller_polls":true,"quit_completion":true});
    if save.is_some() {
        hello["save_digests"] = json!(true);
    }
    let missing = match mode {
        "no-quit" | "false-quit" => Some("quit_completion"),
        "no-polls" | "false-polls" => Some("controller_polls"),
        "no-digests" | "false-digests" => Some("save_digests"),
        _ => None,
    };
    if let Some(key) = missing {
        if mode.starts_with("false-") {
            hello[key] = json!(false);
        } else {
            hello.as_object_mut().unwrap().remove(key);
        }
    }
    peer.reply(hello)?;
    if missing == Some("quit_completion") {
        return peer.expect_closed();
    }
    let files = match save {
        Some(path) => json!([{"file":"save","path":path,"error":null,"conflict":null}]),
        None => json!([]),
    };
    if missing.is_none() {
        let mut observe = json!({"op":"observe"});
        if let Some(path) = save {
            observe["save_digests"] = json!(true);
            peer.expect(observe.clone())?;
            let bytes = if boot == 0 {
                vec![0xff; 32768]
            } else {
                fs::read(path)?
            };
            peer.reply(json!({"session":session,"field":0,"timeline":0,
                "save_digests":{"cartridge":hex::encode(Sha256::digest(bytes))}}))?;
        }
        for port in 1..=4 {
            peer.expect(json!({"op":"attach","pad":format!("p{port}"),"port":port}))?;
            if mode == "session" {
                return peer.expect_closed();
            }
            if mode == "wrong-id" {
                writeln!(
                    peer.connection.get_mut(),
                    r#"{{"ok":true,"id":3,"port":1}}"#
                )?;
                return peer.expect_closed();
            }
            peer.reply(json!({"port":port}))?;
        }
        for i in 0..2 {
            let mut pads = json!({});
            let mut set = json!({});
            let mut ports = vec![];
            let mut polls = vec![];
            for (p, button) in ["south", "start", "west", "dpad_up"]
                .into_iter()
                .enumerate()
            {
                let name = format!("p{}", p + 1);
                let held = if i == 0 { json!([button]) } else { json!([]) };
                set[&name] = json!({"buttons":held});
                pads[&name] = json!({"port":p + 1,"sdl":{"buttons":held}});
                let byte = if i == 0 {
                    [0x80, 0x10, 0x40, 0x08][p]
                } else {
                    0
                };
                ports.push(json!({"buttons":format!("0x{byte:02x}00"),"x":0,"y":0}));
                polls.push(json!({"guest_ticks":10 * i + 5, "bytes":[byte,0,0,0]}));
            }
            peer.expect(json!({"op":"set","pads":set}))?;
            peer.reply(json!({}))?;
            peer.expect(json!({"op":"step","fields":1}))?;
            let outcome = if mode == "budget" {
                "no_field"
            } else {
                "field"
            };
            peer.reply(
                json!({"stop":"fields","ran":1,"next_field":i+1,"files":files,
                "fields":[{"field":i,"timeline":0,"outcome":outcome,"halt":null,
                    "pads":pads,"ports":ports,"polls":polls,"files":files}]}),
            )?;
            if mode == "budget" {
                break;
            }
            peer.expect(observe.clone())?;
            let mut state = json!({"session":session,"field":i+1,"timeline":0,"guest_ticks":10*(i+1),
                "last_polls":{"field":if mode == "stale" { 0 } else { i }, "ports":polls}});
            if let Some(path) = save {
                let mut data = vec![0xff; 32768];
                data[0..4].copy_from_slice(&(boot as u32).to_be_bytes());
                if mode == "fifo" {
                    assert_eq!(i, 0);
                    assert!(Command::new("mkfifo").arg(path).status()?.success());
                } else {
                    fs::write(path, &data)?;
                }
                state["save_digests"] = json!({"cartridge":hex::encode(Sha256::digest(data))});
                state["cartridge_save_busy"] = json!(false);
                state["files"] = files.clone();
            }
            peer.reply(state)?;
            if mode == "fifo" {
                break;
            }
        }
    }
    if let Err(e) = peer.expect(json!({"op":"quit"})) {
        if mode == "fifo" {
            // If the client regresses to a blocking open, the peer's
            // read timeout outlasts the host deadline. Release the
            // blocked reader so the test can fail and reap the child.
            use std::os::unix::fs::OpenOptionsExt;
            let _ = fs::File::options()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(save.unwrap());
        }
        return Err(e);
    }
    let mut reply = json!({"files":files});
    if save.is_some() && missing != Some("save_digests") {
        reply["cartridge_save_busy"] = json!(mode == "busy");
    }
    if matches!(mode, "failed-quit" | "failed-quit-stall") {
        reply["ok"] = json!(false);
        reply["error"] = json!("final write failed");
        reply["files"][0]["error"] = json!("write blocked");
    }
    peer.reply(reply)
}

#[test]
fn authored_probe_and_cold_counter_report_the_intentional_difference_only() -> Result<()> {
    for cold in [false, true] {
        for mismatch in [false, true] {
            let report = run("pass", cold, mismatch)?;
            assert_eq!(
                report["outcome"],
                if mismatch { "fail" } else { "pass" },
                "{report}"
            );
            assert!(
                report["reproduce"]
                    .as_str()
                    .unwrap()
                    .starts_with("cargo xtask four-ports ")
            );
            if cold {
                assert_eq!(report["launches"][0]["progress"]["after_quit"]["word"], 0);
                assert_eq!(report["launches"][1]["progress"]["after_quit"]["word"], 1);
                assert_eq!(
                    report["launches"][1]["progress"]["mounted_at_boot"],
                    report["launches"][0]["progress"]["after_quit"]["sha256"]
                );
            }
            let wanted = if !mismatch {
                json!([])
            } else if cold {
                json!([{"field":"launches[1].progress.after_quit.word","expected":2,"actual":1}])
            } else {
                json!([{"field":"fields[0].polls[0].bytes","expected":[64,0,0,0],"actual":[128,0,0,0]}])
            };
            assert_eq!(report["mismatches"], wanted);
        }
    }
    Ok(())
}

#[test]
fn absent_and_false_capabilities_stop_before_input() -> Result<()> {
    for (capability, modes) in [
        ("controller_polls", ["no-polls", "false-polls"]),
        ("quit_completion", ["no-quit", "false-quit"]),
        ("save_digests", ["no-digests", "false-digests"]),
    ] {
        for mode in modes {
            let cold = capability == "save_digests";
            let report = run(mode, cold, false)?;
            assert_eq!(report["outcome"], "unsupported", "{report}");
            assert_eq!(report["reason"], format!("missing {capability}"));
            let boot = if cold {
                &report["launches"][0]
            } else {
                &report
            };
            assert_eq!(boot["last_ack"], "hello");
            assert_eq!(boot["fields"], json!([]));
            assert_eq!(boot["quit_completed"], capability != "quit_completion");
        }
    }
    Ok(())
}

#[test]
fn a_fifo_in_place_of_the_first_save_cannot_block_the_host() -> Result<()> {
    let report = run("fifo", true, false)?;
    assert_eq!(report["outcome"], "error", "{report}");
    assert!(report["reason"].as_str().unwrap().contains("regular file"));
    let first = &report["launches"][0];
    assert_eq!(first["last_ack"], "observe 0");
    assert_eq!(first["quit_completed"], true);
    assert_eq!(first["exit"], 0);
    Ok(())
}

#[test]
fn a_matched_failed_quit_keeps_final_files_and_waits_for_exit_within_budget() -> Result<()> {
    for (mode, exit, outcome) in [
        ("failed-quit", 23, "error"),
        ("failed-quit-stall", -9, "timed_out"),
    ] {
        let report = run(mode, true, false)?;
        let first = &report["launches"][0];
        assert_eq!(first["exit"], exit, "{report}");
        assert_eq!(report["outcome"], outcome);
        assert_eq!(first["quit_completed"], false);
        assert_eq!(first["quit_failure"]["error"], "final write failed");
        assert_eq!(first["quit_failure"]["files"][0]["error"], "write blocked");
        if exit == 23 {
            assert_eq!(report["reason"], "final write failed");
        }
    }
    Ok(())
}

#[test]
fn busy_quit_cannot_confirm_progress() -> Result<()> {
    let busy = run("busy", true, false)?;
    assert_eq!(busy["outcome"], "error");
    assert_eq!(busy["launches"][0]["quit_completed"], false);
    assert_eq!(busy["launches"][0]["progress"]["busy_at_quit"], true);
    Ok(())
}

#[test]
fn stale_polls_guest_budget_and_structured_startup_failure_are_distinct() -> Result<()> {
    let stale = run("stale", false, false)?;
    assert_eq!(stale["reason"], "inconsistent field observation");
    assert_eq!(stale["quit_completed"], true);
    let budget = run("budget", false, false)?;
    assert_eq!(budget["outcome"], "timed_out");
    assert_eq!(budget["reason"], "guest field budget exhausted");
    assert_eq!(budget["quit_completed"], true);
    let startup = run("init-error", false, false)?;
    assert_eq!(startup["startup"]["stage"], "video");
    assert_eq!(startup["exit"], 3);
    Ok(())
}

#[test]
fn a_stalled_desktop_is_killed_and_reaped_without_disturbing_a_bystander() -> Result<()> {
    let mut bystander = Command::new("sleep").arg("60").spawn()?;
    let startup = run("startup", false, false);
    let session = run("session", false, false);
    let exit = run("exit", false, false);
    let wrong_id = run("wrong-id", false, false);
    assert!(bystander.try_wait()?.is_none());
    bystander.kill()?;
    bystander.wait()?;
    let (startup, session, exit, wrong_id) = (startup?, session?, exit?, wrong_id?);
    for report in [&startup, &session, &exit] {
        assert_eq!(report["outcome"], "timed_out", "{report}");
        assert_eq!(report["exit"], -9);
    }
    assert!(startup.get("startup").is_none() && startup["last_ack"].is_null());
    assert_eq!(session["startup"]["outcome"], "ready");
    assert_eq!(session["hello"]["session"], "session-0");
    assert_eq!(session["last_ack"], "hello");
    assert_eq!(session["quit_completed"], false);
    assert_eq!(exit["quit_completed"], true);
    assert_eq!(wrong_id["last_ack"], "hello");
    assert_eq!(wrong_id["exit"], -9);
    assert_eq!(wrong_id["outcome"], "error");
    Ok(())
}
