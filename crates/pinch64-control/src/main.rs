// SPDX-License-Identifier: GPL-3.0-or-later

mod four_ports;
#[cfg(all(target_os = "linux", test))]
#[path = "../tests/support/mod.rs"]
mod peer;
mod process;
#[cfg(target_os = "linux")]
mod vpad;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use pinch64_control::{Deadline, Refused, Session, read_control_file};
use serde_json::Value;
use signal_hook::{
    consts::{SIGINT, SIGTERM},
    flag,
};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Write},
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

#[derive(Parser)]
#[command(bin_name = "cargo xtask")]
struct Cli {
    #[command(subcommand)]
    task: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Drive a local pinch64-desktop --cartridge --control FILE session.
    Control {
        file: PathBuf,
        /// Seconds to wait for connection or any reply.
        #[arg(long, default_value = "60", value_parser = seconds)]
        timeout: Duration,
        #[command(subcommand)]
        command: Control,
    },
    /// Run the public four-controller cartridge against a fresh SDL desktop.
    FourPorts(four_ports::Options),
    /// Exercise Linux evdev and force feedback with uinput gamepads.
    #[cfg(target_os = "linux")]
    #[command(subcommand)]
    Vpad(vpad::Task),
}

#[derive(Subcommand)]
enum Control {
    /// Print the endpoint, including its private token.
    Wait,
    /// Send JSON request lines. Blank lines and # comments are ignored.
    Run {
        /// Input file or - for stdin.
        scenario: PathBuf,
    },
}

fn seconds(value: &str) -> Result<Duration, &'static str> {
    value
        .parse()
        .ok()
        .and_then(|n| Duration::try_from_secs_f64(n).ok())
        .filter(|&duration| Deadline::after(duration).is_ok())
        .ok_or("seconds must be positive, finite and supported by the host")
}

fn cancellation() -> Result<Arc<AtomicBool>> {
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM] {
        flag::register(signal, stop.clone())?;
    }
    Ok(stop)
}

fn run() -> Result<ExitCode> {
    match Cli::parse().task {
        Task::Control {
            file,
            timeout,
            command,
        } => match command {
            Control::Wait => println!("{}", read_control_file(&file, Deadline::after(timeout)?)?),
            Control::Run { scenario } => {
                let lines: Box<dyn BufRead> = if scenario.as_os_str() == "-" {
                    Box::new(io::stdin().lock())
                } else {
                    Box::new(BufReader::new(File::open(scenario)?))
                };
                requests(
                    Session::connect(&file, timeout)?,
                    lines,
                    io::stdout().lock(),
                )?;
            }
        },
        Task::FourPorts(options) => return options.run(),
        #[cfg(target_os = "linux")]
        Task::Vpad(task) => return task.run(),
    }
    Ok(ExitCode::SUCCESS)
}

fn requests(mut session: Session, lines: impl BufRead, mut out: impl Write) -> Result<()> {
    writeln!(out, "{}", session.hello)?;
    out.flush()?;
    for (i, line) in lines.lines().enumerate() {
        let number = i + 1;
        let line = line?;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let request: Value =
            serde_json::from_str(line).with_context(|| format!("line {number}"))?;
        ensure!(
            request.is_object(),
            "line {number}: a request is a JSON object"
        );
        let op = request["op"].as_str().unwrap_or("?").to_owned();
        let result = session.send(request);
        if op == "quit"
            && let Err(e) = &result
            && let Some(failure) = e.downcast_ref::<Refused>()
            && failure.reply.get("files").is_some()
        {
            writeln!(out, "{}", failure.reply)?;
            out.flush()?;
        }
        let reply = result.with_context(|| format!("line {number} ({op})"))?;
        writeln!(out, "{reply}")?;
        out.flush()?;
        if op == "quit" {
            break;
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    run().unwrap_or_else(|e| {
        eprintln!("pinch64-control: {e:#}");
        ExitCode::FAILURE
    })
}
