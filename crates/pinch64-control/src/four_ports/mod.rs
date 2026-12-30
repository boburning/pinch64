// SPDX-License-Identifier: GPL-3.0-or-later

//! The public four-port reproduction and its ordinary-save cold return.
//! One private directory per invocation. Only the cartridge and save pass
//! between the two processes of a cold return.

mod evidence;
#[cfg(test)]
mod tests;

use crate::{
    cancellation,
    process::{OwnedChild, private_directory},
    seconds,
};
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use evidence::{Incomplete, check_files, exercise, saved_counter};
use pinch64_ci::{capture_until, isolated_repository};
use pinch64_control::{Deadline, Session, open_regular};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::atomic::AtomicBool,
    time::Duration,
};

const ROM: &str = "900ac13d72ffd76b6e9e4edf7c60a08df9e7bf778c01ecb7abb978782ff760ce";
const COUNTER: &str = "25547a6d77e00ab664d312ef9cc61d4b03becc05510d6f5044d4fe16f81525c6";
const SRAM_BYTES: usize = 32 * 1024;
const BUTTONS: [&str; 4] = ["south", "start", "west", "dpad_up"];
const DRIVERS: [(&str, &str); 4] = [
    ("SDL_VIDEO_DRIVER", "offscreen"),
    ("SDL_AUDIO_DRIVER", "dummy"),
    ("SDL_RENDER_DRIVER", "software"),
    ("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", "0x0000/0x0000"),
];

#[derive(Args)]
pub struct Options {
    /// Directory containing pinch64-desktop and examples/four-port-probe.
    #[arg(long, default_value = "target/release")]
    bin_dir: PathBuf,
    /// Seconds per process.
    #[arg(long, default_value = "60", value_parser = seconds)]
    timeout: Duration,
    /// Check ordinary SRAM across two launches.
    #[arg(long)]
    cold_return: bool,
    /// Deliberately expect B on port 1 or a count of 2 after cold return.
    #[arg(long)]
    mismatch: bool,
}

fn source_identity(root: &Path, stop: &AtomicBool) -> Option<Value> {
    let git = |args: &[&str]| {
        let (ok, text) = capture_until(
            isolated_repository("git", root)
                .arg("--no-optional-locks")
                .args(args),
            None,
            Duration::from_secs(30),
            Some(stop),
        )
        .ok()?;
        ok.then_some(text)
    };
    let revision = git(&["rev-parse", "--verify", "HEAD^{commit}"])?;
    let dirty = !git(&["status", "--porcelain", "--untracked-files=no"])?.is_empty();
    Some(json!({"revision": revision.trim(), "dirty": dirty}))
}

fn host() -> [&'static str; 2] {
    use env::consts::{ARCH, OS};
    match (OS, ARCH) {
        ("linux", _) => ["Linux", ARCH],
        ("windows", "x86_64") => ["Windows", "AMD64"],
        ("windows", "aarch64") => ["Windows", "ARM64"],
        ("macos", "aarch64") => ["Darwin", "arm64"],
        ("macos", _) => ["Darwin", ARCH],
        _ => [OS, ARCH],
    }
}

fn digest(file: &Path) -> Result<String> {
    let file = open_regular(file)?;
    let length = file.metadata()?.len();
    let mut input = file.take(length);
    let mut state = Sha256::new();
    let mut bytes = [0; 64 * 1024];
    loop {
        let n = input.read(&mut bytes)?;
        if n == 0 {
            ensure!(
                input.limit() == 0 && input.get_ref().metadata()?.len() == length,
                "file changed size while hashing"
            );
            return Ok(hex::encode(state.finalize()));
        }
        state.update(&bytes[..n]);
    }
}

fn result(report: &mut Value, cold: bool, run: Result<()>) -> ExitCode {
    let (outcome, reason) = match run {
        Err(e) => {
            let outcome = match e.downcast_ref::<Incomplete>() {
                Some(Incomplete::Unsupported(_)) => "unsupported",
                Some(Incomplete::Budget) => "timed_out",
                None if e
                    .downcast_ref::<io::Error>()
                    .is_some_and(|e| e.kind() == io::ErrorKind::TimedOut) =>
                {
                    "timed_out"
                }
                None => "error",
            };
            (
                outcome,
                format!("{e:#}").chars().take(512).collect::<String>(),
            )
        }
        Ok(()) if report["mismatches"] == json!([]) => {
            report["outcome"] = json!("pass");
            return ExitCode::SUCCESS;
        }
        Ok(()) if cold => ("fail", "guest input or progress differs".to_owned()),
        Ok(()) => ("fail", "guest controller bytes differ".to_owned()),
    };
    report["reason"] = json!(reason);
    report["outcome"] = json!(outcome);
    ExitCode::FAILURE
}

impl Options {
    pub fn run(self) -> Result<ExitCode> {
        let stop = cancellation()?;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let args = env::args_os()
            .skip(1)
            .map(|s| s.into_string().ok())
            .collect::<Option<Vec<_>>>();
        let reproduce = args.as_ref().and_then(|args| {
            shlex::try_join(
                ["cargo", "xtask"]
                    .into_iter()
                    .chain(args.iter().map(String::as_str)),
            )
            .ok()
        });
        // Joybus high byte for A, Start, B, D-up, then neutral. The
        // negative control changes one expectation, never the inputs.
        let mut pressed = [128u8, 16, 64, 8];
        if self.mismatch && !self.cold_return {
            pressed[0] = 64;
        }
        let neutral = [[0; 4]; 4];
        let mut report = json!({
            "case": if self.cold_return { "sdl-save-return" } else { "sdl-four-ports" },
            "source": source_identity(&root, &stop), "host": host(),
            "reproduce": reproduce, "timeout_seconds": self.timeout.as_secs_f64(),
            "drivers": DRIVERS.into_iter().collect::<std::collections::BTreeMap<_, _>>(),
            "buttons": BUTTONS,
            "expected": [pressed.map(|b| [b, 0, 0, 0]), neutral],
            "mismatches": [], "reason": null,
        });
        if !self.cold_return {
            report["fields"] = json!([]);
            report["last_ack"] = Value::Null;
            report["quit_completed"] = json!(false);
        }
        let run = self.run_in_private_dir(&mut report, &stop);
        let code = result(&mut report, self.cold_return, run);
        println!("{report}");
        Ok(code)
    }

    fn run_in_private_dir(&self, report: &mut Value, stop: &AtomicBool) -> Result<()> {
        let private = private_directory(&env::temp_dir())?;
        let directory = dunce::canonicalize(private.path())?;
        let bin =
            dunce::canonicalize(&self.bin_dir).context("cannot locate the binary directory")?;
        let desktop = bin.join(format!("pinch64-desktop{}", env::consts::EXE_SUFFIX));
        let probe = bin.join(format!(
            "examples/four-port-probe{}",
            env::consts::EXE_SUFFIX
        ));
        report["desktop_sha256"] = json!(digest(&desktop).context("cannot hash desktop")?);
        let cartridge = directory.join("four.z64");
        let mut command = Command::new(probe);
        command
            .current_dir(&directory)
            .stdout(fs::File::create_new(&cartridge)?);
        if self.cold_return {
            command.arg("--count-sram");
        }
        let deadline = Deadline::after(self.timeout)?.cancellable(stop);
        let mut probe = OwnedChild::start(&mut command).context("cannot start probe")?;
        let status = probe
            .wait(deadline)
            .inspect_err(|_| {
                if let Err(error) = probe.reap() {
                    report["cleanup_error"] = json!(error.to_string());
                }
            })
            .context("four-port-probe")?;
        drop(probe);
        ensure!(status.success(), "probe exited with {status}");
        report["rom_sha256"] = json!(digest(&cartridge)?);
        ensure!(
            report["rom_sha256"] == if self.cold_return { COUNTER } else { ROM },
            "wrong diagnostic cartridge"
        );

        let run = if self.cold_return {
            self.cold_boots(report, &directory, &desktop, &cartridge, stop)
        } else {
            self.launch(report, &directory, &desktop, &cartridge, None, stop)
        };
        private.close().context("cannot remove private profile")?;
        run
    }

    fn cold_boots(
        &self,
        report: &mut Value,
        directory: &Path,
        desktop: &Path,
        cartridge: &Path,
        stop: &AtomicBool,
    ) -> Result<()> {
        let save = directory.join("counter.sav");
        let mut initial = json!(hex::encode(Sha256::digest([0xff; SRAM_BYTES])));
        report["launches"] = json!([]);
        for (index, word) in [0, if self.mismatch { 2 } else { 1 }]
            .into_iter()
            .enumerate()
        {
            let profile = directory.join(format!("boot-{index}"));
            fs::create_dir(&profile)?;
            let mut boot = json!({
                "expected": report["expected"], "rom_sha256": report["rom_sha256"],
                "fields": [], "mismatches": [], "last_ack": null, "quit_completed": false,
                "progress": {"expected_at_boot": initial, "expected_word": word},
            });
            let outcome = self.launch(&mut boot, &profile, desktop, cartridge, Some(&save), stop);
            report["launches"].as_array_mut().unwrap().push(boot);
            outcome?;
            if index == 1 {
                ensure!(
                    report["launches"][1]["hello"]["session"]
                        != report["launches"][0]["hello"]["session"],
                    "expected a new session"
                );
            }
            for mut mismatch in report["launches"][index]["mismatches"]
                .as_array()
                .unwrap()
                .clone()
            {
                mismatch["field"] = json!(format!(
                    "launches[{index}].{}",
                    mismatch["field"].as_str().unwrap()
                ));
                report["mismatches"].as_array_mut().unwrap().push(mismatch);
            }
            let final_save = saved_counter(&save)?;
            let boot = &mut report["launches"][index];
            boot["progress"]["after_quit"] = final_save.clone();
            ensure!(
                final_save == boot["fields"][1]["committed"],
                "save changed at shutdown"
            );
            if final_save["word"] != word {
                report["mismatches"].as_array_mut().unwrap().push(json!({
                    "field": format!("launches[{index}].progress.after_quit.word"),
                    "expected": word, "actual": final_save["word"],
                }));
            }
            initial = final_save["sha256"].clone();
        }
        Ok(())
    }

    fn launch(
        &self,
        report: &mut Value,
        directory: &Path,
        desktop: &Path,
        cartridge: &Path,
        save: Option<&Path>,
        stop: &AtomicBool,
    ) -> Result<()> {
        let endpoint = directory.join("session");
        let startup = tempfile::NamedTempFile::new_in(directory)?;
        let mut command = Command::new(desktop);
        for (var, _) in env::vars_os() {
            if var.to_string_lossy().starts_with("SDL_") {
                command.env_remove(var);
            }
        }
        for key in ["HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
            command.env(key, directory);
        }
        command
            .current_dir(directory)
            .envs(DRIVERS)
            .args(["--cartridge", "--control"])
            .arg(&endpoint)
            .args(["--scale", "1", "--startup-json", "--no-pacing"])
            .stdout(startup.reopen()?)
            .stderr(Stdio::null());
        if let Some(path) = save {
            command.arg("--save").arg(path);
        }
        command.arg(cartridge);
        let limit = Deadline::after(self.timeout)?;
        let play = limit.cancellable(stop);
        play.remaining()?;
        let mut child = OwnedChild::start(&mut command)?;
        let run = (|| -> Result<()> {
            // The endpoint is reserved before video initialization. Wait
            // for the event loop to reach control readiness first.
            report["startup"] = read_startup(&mut child, startup.as_file(), play)?;
            let startup = &report["startup"];
            if startup["outcome"] == "error" {
                child.wait(play)?;
                bail!("desktop initialization failed");
            }
            ensure!(
                startup["outcome"] == "ready" && startup["stage"] == "control",
                "desktop did not reach control readiness"
            );
            let mut session = Session::connect_until(&endpoint, play)?;
            let outcome = exercise(&mut session, report, save, play);
            // On cancellation between requests, allow a clean shutdown
            // under the original deadline. Never reuse an uncertain stream.
            if !session.pending()
                && session.hello["quit_completion"] == true
                && child.exited()?.is_none()
            {
                let digests = session.hello["save_digests"] == true;
                let reply = child.quit(session, limit, report)?;
                let confirmation = check_quit(report, save, &reply, digests);
                let status = child.wait(limit)?;
                confirmation?;
                ensure!(status.success(), "desktop exit failed");
                ensure!(!endpoint.try_exists()?, "control endpoint left behind");
            }
            outcome?;
            play.remaining()?;
            ensure!(report["quit_completed"] == true, "quit did not complete");
            Ok(())
        })();
        let cleanup = child.record_exit(report);
        if run
            .as_ref()
            .err()
            .and_then(|e| e.downcast_ref::<io::Error>())
            .is_some_and(|e| e.kind() == io::ErrorKind::TimedOut)
        {
            return Err(
                io::Error::new(io::ErrorKind::TimedOut, "desktop host deadline expired").into(),
            );
        }
        run?;
        cleanup?;
        Ok(())
    }
}

fn check_quit(report: &mut Value, save: Option<&Path>, reply: &Value, digests: bool) -> Result<()> {
    check_files(&reply["files"], save)?;
    // Preserve unsupported for an older adapter that can finish a quit
    // but has neither save digests nor a save-busy observation.
    if save.is_some() && digests {
        report["progress"]["busy_at_quit"] = reply["cartridge_save_busy"].clone();
        ensure!(
            reply["cartridge_save_busy"] == false,
            "save busy or unconfirmed at quit"
        );
    }
    report["quit_completed"] = json!(true);
    Ok(())
}

fn read_startup(child: &mut OwnedChild, file: &fs::File, deadline: Deadline<'_>) -> Result<Value> {
    // A separate file position avoids blocking on a pipe held by a
    // stalled process. Keep the original 1024-byte startup line bound.
    let mut reader = BufReader::new(file.take(1024));
    let mut line = Vec::new();
    loop {
        deadline.remaining()?;
        let done = child.exited()?.is_some();
        reader.read_until(b'\n', &mut line)?;
        if line.last() == Some(&b'\n') {
            break;
        }
        ensure!(
            !done && line.len() < 1024,
            "missing or incomplete desktop startup report"
        );
        deadline.pause(Duration::from_millis(10))?;
    }
    let startup: Value = serde_json::from_slice(&line)?;
    ensure!(
        startup["format"] == "pinch64-desktop-startup"
            && startup["version"] == 1
            && startup["requests_attempted"] == 0,
        "unexpected desktop startup report"
    );
    Ok(startup)
}
