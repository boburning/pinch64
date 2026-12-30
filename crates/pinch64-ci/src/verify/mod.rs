// SPDX-License-Identifier: GPL-3.0-or-later

//! The workflow owns platform selection, environment, deadlines and steps.
//! These are the steps where successful processes alone cannot prove a pass.

mod native;
mod renderer;
mod windows;
mod workspace;

use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    env,
    io::{self, BufRead, BufReader, Write},
    process::Command,
};

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Suite {
    Interpreter,
    Room,
    Hybrid,
    Workspace,
    RoomFullDisk,
    RdpImport,
    RdpDispatch,
    RdpSelection,
    HostImport,
    HostMirror,
    Scenes,
    ArmFunctions,
    ArmSweeps,
    WindowsSlint,
    WindowsStorage,
    WindowsWriters,
    WindowsLink,
    WindowsService,
}

impl Suite {
    pub fn run(self) -> Result<()> {
        match self {
            Self::Interpreter => native::interpreter(),
            Self::Room => passed(
                test(&[
                    "-p",
                    "pinch64-headless",
                    "--features",
                    "room",
                    "--test",
                    "cartridge_run",
                    "room::",
                ]),
                &[],
            ),
            Self::Hybrid => native::hybrid(),
            Self::Workspace => workspace::run(),
            Self::RoomFullDisk => {
                let case =
                    "player::room_tests::a_room_stays_open_if_a_full_disk_is_found_as_it_ends";
                passed(
                    test(&[
                        "-p",
                        "pinch64-player",
                        "--lib",
                        case,
                        "--",
                        "--ignored",
                        "--exact",
                    ]),
                    &[case],
                )
            }
            Self::RdpImport => renderer::import(),
            Self::RdpDispatch => renderer::dispatch(),
            Self::RdpSelection => renderer::selection(),
            Self::HostImport => renderer::host_import(),
            Self::HostMirror => renderer::host_mirror(),
            Self::Scenes => renderer::scenes(),
            Self::ArmFunctions => native::functions(),
            Self::ArmSweeps => native::sweeps(),
            Self::WindowsSlint => windows::slint(),
            Self::WindowsStorage => windows::storage(),
            Self::WindowsWriters => windows::writers(),
            Self::WindowsLink => windows::link(),
            Self::WindowsService => windows::service(),
        }
    }
}

fn cargo(verb: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cmd.args([verb, "--locked"]).args(args);
    cmd
}

fn test(args: &[&str]) -> Command {
    cargo("test", args)
}

fn run(cmd: &mut Command) -> Result<()> {
    let status = cmd
        .status()
        .with_context(|| format!("Could not run {cmd:?}"))?;
    ensure!(status.success(), "{cmd:?} failed with {status}");
    Ok(())
}

/// Copy lines as they arrive. Only renderer diagnostics need the combined
/// stream. Compiler diagnostics must never satisfy a libtest expectation.
fn observe(mut cmd: Command, combined: bool, mut inspect: impl FnMut(&str)) -> Result<()> {
    let (reader, writer) = io::pipe()?;
    if combined {
        cmd.stderr(writer.try_clone()?);
    }
    let label = format!("{:?}", cmd.get_program());
    let mut child = cmd
        .stdout(writer)
        .spawn()
        .with_context(|| format!("Could not start {label}"))?;
    drop(cmd); // Close the parent's writers before reading to EOF.
    let mut input = BufReader::new(reader);
    let mut out = io::stdout().lock();
    let mut line = Vec::new();
    let result = (|| -> io::Result<()> {
        while input.read_until(b'\n', &mut line)? != 0 {
            out.write_all(&line)?;
            if let Ok(text) = std::str::from_utf8(&line) {
                inspect(text.trim_end_matches(['\r', '\n']));
            }
            line.clear();
        }
        out.flush()
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    ensure!(status.success(), "{label} failed with {status}");
    Ok(())
}

#[derive(Default)]
struct Results {
    counts: BTreeMap<String, usize>,
    passed: usize,
}

impl Results {
    fn line(&mut self, line: &str) {
        if let Some(name) = line
            .strip_prefix("test ")
            .and_then(|s| s.strip_suffix(" ... ok"))
        {
            *self.counts.entry(name.into()).or_default() += 1;
        }
        if let Some((n, _)) = line
            .strip_prefix("test result: ok. ")
            .and_then(|s| s.split_once(" passed;"))
            && let Ok(n) = n.parse::<usize>()
        {
            self.passed = self.passed.saturating_add(n);
        }
    }

    fn require(&self, names: &[&str]) -> Result<()> {
        ensure!(self.passed > 0, "No passing libtest summary");
        let missing: Vec<_> = names
            .iter()
            .filter(|name| self.counts.get(**name) != Some(&1))
            .collect();
        ensure!(missing.is_empty(), "Expected one pass each for {missing:?}");
        Ok(())
    }
}

fn passed(command: Command, names: &[&str]) -> Result<()> {
    let mut results = Results::default();
    observe(command, false, |line| results.line(line))?;
    results.require(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filter_may_exit_zero_without_running_any_tests() {
        let mut r = Results::default();
        r.line("test result: ok. 0 passed; 0 failed; 0 ignored");
        assert!(r.require(&[]).is_err());
        r.line("test result: ok. 2 passed; 0 failed; 1 ignored");
        r.line("test another_mod::case ... ok");
        r.line("test case ... ignored");
        r.line("test case ... ok ");
        r.require(&[]).unwrap();
        assert!(r.require(&["case"]).is_err());
        r.line("test case ... ok");
        r.require(&["case"]).unwrap();
        r.line("test case ... ok");
        assert!(r.require(&["case"]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_late_command_failure_or_a_pass_on_stderr_never_qualifies() {
        let stub = |s: &str| {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", s]);
            cmd
        };
        let pass = "printf 'test one ... ok\\r\\ntest result: ok. 1 passed; 0 failed\\r\\n'";
        passed(stub(pass), &["one"]).unwrap();
        assert!(passed(stub(&format!("{pass}; exit 3")), &["one"]).is_err());
        assert!(passed(stub(&format!("{pass} >&2")), &["one"]).is_err());
        assert!(passed(stub(":"), &[]).is_err());
    }
}
