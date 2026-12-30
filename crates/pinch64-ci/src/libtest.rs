// SPDX-License-Identifier: GPL-3.0-or-later

//! Stream child output and require actual Rust test passes even when a filter matches nothing.

use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader, Write},
    process::Command,
};

/// Copy lines as they arrive. Only renderer diagnostics need the combined
/// stream. Compiler diagnostics must never satisfy a libtest expectation.
pub fn observe(cmd: Command, combined: bool, inspect: impl FnMut(&str)) -> Result<()> {
    observe_to(cmd, combined, inspect, io::stdout().lock())
}

fn observe_to(
    mut cmd: Command,
    combined: bool,
    mut inspect: impl FnMut(&str),
    mut out: impl Write,
) -> Result<()> {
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
pub struct Results {
    counts: BTreeMap<String, usize>,
    passed: usize,
}

impl Results {
    pub fn passed(&self) -> usize {
        self.passed
    }

    pub fn line(&mut self, line: &str) {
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

    pub fn require(&self, names: &[&str]) -> Result<()> {
        ensure!(self.passed > 0, "No passing libtest summary");
        let missing: Vec<_> = names
            .iter()
            .filter(|name| self.counts.get(**name) != Some(&1))
            .collect();
        ensure!(missing.is_empty(), "Expected one pass each for {missing:?}");
        Ok(())
    }
}

pub fn passed(command: Command, names: &[&str]) -> Result<()> {
    passed_to(command, names, io::stdout().lock())
}

fn passed_to(command: Command, names: &[&str], out: impl Write) -> Result<()> {
    let mut results = Results::default();
    observe_to(command, false, |line| results.line(line), out)?;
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
            // Keep simulated libtest results out of the actual test log.
            cmd.args(["-c", s]).stderr(std::process::Stdio::piped());
            cmd
        };
        let pass = "printf 'test one ... ok\\r\\ntest result: ok. 1 passed; 0 failed\\r\\n'";
        let mut out = Vec::new();
        passed_to(stub(pass), &["one"], &mut out).unwrap();
        assert_eq!(
            out,
            b"test one ... ok\r\ntest result: ok. 1 passed; 0 failed\r\n"
        );
        assert!(passed_to(stub(&format!("{pass}; exit 3")), &["one"], io::sink()).is_err());
        out.clear();
        assert!(passed_to(stub(&format!("{pass} >&2")), &["one"], &mut out).is_err());
        assert!(out.is_empty());
        assert!(passed_to(stub(":"), &[], io::sink()).is_err());
    }
}
