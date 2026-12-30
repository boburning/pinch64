// SPDX-License-Identifier: GPL-3.0-or-later

//! Local driver qualification for the test executables packaged by `cargo xtask package rdp`.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::Path,
    process::{Command, ExitCode, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(test)]
mod tests;

const FIXTURES: &str = include_str!("fixtures.json");
const ALLOW_IMPORT: &str = "PARALLEL_RDP_ALLOW_EXTERNAL_HOST";
const TIMEOUT: Duration = Duration::from_secs(60);
const LIMIT: usize = 64 * 1024;

#[derive(Deserialize, Serialize)]
struct Fixture {
    binary: String,
    test: String,
    renderers: usize,
    expectation: String,
}

#[derive(Default, Serialize)]
struct Counts {
    executed: usize,
    passed: usize,
    failed: usize,
    unsupported: usize,
}

#[derive(Default)]
struct ResultRow {
    executed: bool,
    observations: Vec<Value>,
    unsupported: bool,
}

struct Capture {
    success: bool,
    stdout: String,
    stderr: String,
}

// Drain both pipes concurrently. Keep a bounded prefix on stdout and the
// tail of stderr, where libtest prints the panic after Vulkan startup logs.
fn drain(mut pipe: impl Read + Send + 'static, tail: bool) -> mpsc::Receiver<io::Result<String>> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut read = || -> io::Result<String> {
            let mut bytes = Vec::new();
            let mut buf = [0; 8192];
            loop {
                let n = pipe.read(&mut buf)?;
                if n == 0 {
                    return Ok(String::from_utf8_lossy(&bytes).into_owned());
                }
                bytes.extend_from_slice(&buf[..n]);
                if bytes.len() > LIMIT {
                    if tail {
                        bytes.drain(..bytes.len() - LIMIT);
                    } else {
                        bytes.truncate(LIMIT);
                        io::copy(&mut pipe, &mut io::sink())?;
                        return Ok(String::from_utf8_lossy(&bytes).into_owned());
                    }
                }
            }
        };
        let _ = send.send(read());
    });
    receive
}

fn capture(cmd: &mut Command, timeout: Duration, pending: &mut Option<u32>) -> io::Result<Capture> {
    if let Some(pid) = pending {
        return Err(io::Error::other(format!(
            "not started, process {pid} may still be running"
        )));
    }
    let deadline = Instant::now() + timeout;
    let expired = || io::Error::new(io::ErrorKind::TimedOut, "fixture timed out");
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    *pending = Some(child.id());
    let out = drain(child.stdout.take().unwrap(), false);
    let err = drain(child.stderr.take().unwrap(), true);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                *pending = None;
                let finish = |pipe: mpsc::Receiver<_>| {
                    pipe.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .map_err(|_| expired())?
                };
                let stdout = finish(out)?;
                let stderr = finish(err)?;
                // A completed child and already queued output can both be late.
                if Instant::now() >= deadline {
                    return Err(expired());
                }
                return Ok(Capture {
                    success: status.success(),
                    stdout,
                    stderr,
                });
            }
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            other => {
                let failure = other.err().unwrap_or_else(expired);
                // Termination is a request. Require observed exit before
                // starting anything else, even if the driver is stuck.
                let _ = child.kill();
                let grace = Instant::now() + Duration::from_secs(2);
                while Instant::now() < grace {
                    if let Ok(Some(_)) = child.try_wait() {
                        *pending = None;
                        return Err(failure);
                    }
                    thread::sleep(Duration::from_millis(20));
                }
                return Err(io::Error::other(format!(
                    "{failure}, could not confirm exit of process {}",
                    child.id()
                )));
            }
        }
    }
}

fn os_version(_pending: &mut Option<u32>) -> String {
    #[cfg(windows)]
    if let Some(root) = env::var_os("SystemRoot")
        && let Ok(output) = capture(
            Command::new(Path::new(&root).join("System32").join("cmd.exe"))
                .args(["/d", "/c", "ver"]),
            Duration::from_secs(5),
            _pending,
        )
        && output.success
    {
        return output.stdout.trim().to_string();
    }
    #[cfg(target_os = "linux")]
    if let Ok(kernel) = fs::read_to_string("/proc/sys/kernel/osrelease") {
        return format!("Linux {}", kernel.trim());
    }
    format!("{} (version unavailable)", env::consts::OS)
}

fn read_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::other("expected a regular package file"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other("oversized package file"));
    }
    Ok(bytes)
}

fn verified(root: &Path, name: &str, manifest: &Value) -> Result<(), String> {
    let mut path = root.to_owned();
    for part in name.split('/') {
        if matches!(part, "" | "." | "..") || part.contains(['\\', ':']) {
            return Err("invalid package file name".into());
        }
        path.push(part);
        if path.is_symlink() {
            return Err(format!("unexpected link for {name}"));
        }
    }
    let expected = &manifest["files"][name];
    let bytes = read_file(&path, 128 << 20).map_err(|error| format!("{name}: {error}"))?;
    let digest: String = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if expected["sha256"] != digest {
        return Err(format!("missing or mismatched digest for {name}"));
    }
    Ok(())
}

fn check_path(report: &Value, mirror: bool) -> Result<(), String> {
    let profile = &report["profile"];
    if profile["native_source_sha256"] != env!("PINCH64_RDP_SOURCE")
        || profile["shader_bank_sha256"] != env!("PINCH64_RDP_SHADER_BANK")
        || profile["frontend"] != false
        || profile["render_scale"] != 1
        || !profile["enabled"].is_object()
        || !profile["shader"].is_string()
        || !report["device_name"].is_string()
        || !report["driver_version"].is_number()
    {
        return Err("incomplete or unexpected native 1x renderer profile".into());
    }
    let fallback = &profile["import_fallback"];
    match profile["rdram"].as_str() {
        Some("imported") if !mirror && fallback.is_null() => Ok(()),
        Some("mirrored")
            if fallback["property"].is_string()
                && (fallback["property"] == ALLOW_IMPORT) == mirror =>
        {
            Ok(())
        }
        _ => Err(format!(
            "unexpected RDRAM path {} with fallback {}",
            profile["rdram"], fallback
        )),
    }
}

fn assess(
    row: &mut ResultRow,
    output: Capture,
    fixture: &Fixture,
    mirror: bool,
) -> Result<(), String> {
    let title = format!("test {} ...", fixture.test);
    let pass = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured;";
    let fail = "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured;";
    let lines = output.stdout.lines();
    let passed = lines.clone().any(|line| line.starts_with(pass));
    let failed = lines.clone().any(|line| line.starts_with(fail));
    row.executed = (passed ^ failed) && lines.clone().any(|line| line.trim_end() == title);
    for line in lines.filter_map(|line| line.strip_prefix("PINCH64_FIXTURE ")) {
        if row.observations.len() == fixture.renderers {
            return Err("extra renderer observation".into());
        }
        let data: Value = serde_json::from_str(line).map_err(|_| "invalid renderer observation")?;
        row.observations.push(data);
    }
    if !row.executed {
        return Err("no single completed exact test (missing, ignored or interrupted)".into());
    }
    for report in &row.observations {
        if let Some(reason) = report["error"].as_str() {
            row.unsupported = !output.success && failed && report["unsupported"] == true;
            return Err(reason.to_owned());
        }
        check_path(report, mirror)?;
    }
    if !output.success || !passed {
        // Keep the assertion and its first mismatches. Leave general driver logs local.
        return Err(output
            .stderr
            .split_once("panicked at ")
            .map(|(_, message)| message.lines().take(6).collect::<Vec<_>>().join("\n"))
            .unwrap_or_else(|| {
                if output.stderr.len() >= LIMIT {
                    "test process failed (stderr truncated)".into()
                } else {
                    "test process failed".into()
                }
            }));
    }
    if row.observations.len() != fixture.renderers {
        return Err("missing renderer observation".into());
    }
    Ok(())
}

fn run_fixture(
    root: &Path,
    manifest: &Value,
    fixture: &Fixture,
    mirror: bool,
    row: &mut ResultRow,
    pending: &mut Option<u32>,
) -> Result<(), String> {
    let binary = format!("{}{}", fixture.binary, env::consts::EXE_SUFFIX);
    verified(root, &binary, manifest)?;
    let mut command = Command::new(root.join(binary));
    for (name, _) in env::vars_os() {
        let upper = name.to_string_lossy().to_ascii_uppercase();
        if [
            "PINCH64_RDP_",
            "PARALLEL_RDP_",
            "RDP_DEBUG",
            "VI_DEBUG",
            "GRANITE_",
            "RUST_",
        ]
        .iter()
        .any(|prefix| upper.starts_with(prefix))
        {
            command.env_remove(name);
        }
    }
    if mirror {
        command.env(ALLOW_IMPORT, "0");
    }
    command
        .current_dir(root)
        .env("PINCH64_FIXTURE_REPORT", "1")
        .args([
            "--exact",
            &fixture.test,
            "--nocapture",
            "--test-threads=1",
            "--color=never",
        ]);
    let output = capture(&mut command, TIMEOUT, pending).map_err(|error| error.to_string())?;
    assess(row, output, fixture, mirror)
}

fn qualify(root: &Path, manifest: Value, executable: &Path) -> (Value, bool) {
    let fixtures: Vec<Fixture> = serde_json::from_str(FIXTURES).expect("built-in fixture list");
    let runner = executable.file_name().unwrap().to_string_lossy();
    let package = verified(root, &runner, &manifest).and_then(|()| {
        if manifest["format"] != "pinch64-driver-package/v1"
            || manifest["commit"] != option_env!("PINCH64_DRIVER_COMMIT").unwrap_or("")
            || manifest["fixtures"] != json!(fixtures)
            || manifest["native_source_sha256"] != env!("PINCH64_RDP_SOURCE")
            || manifest["shader_bank_sha256"] != env!("PINCH64_RDP_SHADER_BANK")
        {
            return Err("package identity or fixture list mismatch".to_string());
        }
        // Check notices and app-local runtime files too. A system-wide DLL
        // could otherwise hide a damaged extraction. Verify each fixture
        // executable immediately before use so other tests can still run.
        let files = manifest["files"]
            .as_object()
            .ok_or("missing file inventory")?;
        for name in files.keys() {
            if name != &*runner
                && !fixtures
                    .iter()
                    .any(|case| *name == format!("{}{}", case.binary, env::consts::EXE_SUFFIX))
            {
                verified(root, name, &manifest)?;
            }
        }
        Ok(())
    });

    let mut pending = None;
    let os = os_version(&mut pending);
    let mut counts = Counts::default();
    let mut rows = Vec::new();
    let mut observations = Vec::new();
    let mut first_problem = None;
    for (mode, mirror) in [("default", false), ("forced_mirror", true)] {
        for fixture in &fixtures {
            let mut row = ResultRow::default();
            let result = package.clone().and_then(|()| {
                run_fixture(root, &manifest, fixture, mirror, &mut row, &mut pending)
            });
            counts.executed += usize::from(row.executed);
            let problem = result
                .err()
                .map(|reason| reason.chars().take(600).collect::<String>());
            let status = if let Some(reason) = &problem {
                first_problem.get_or_insert_with(|| format!("{mode} {}: {reason}", fixture.test));
                if row.unsupported {
                    counts.unsupported += 1;
                    "unsupported"
                } else {
                    counts.failed += 1;
                    "failed"
                }
            } else {
                counts.passed += 1;
                "passed"
            };
            let mut indices = Vec::new();
            for observation in row.observations {
                let index = observations
                    .iter()
                    .position(|prior| *prior == observation)
                    .unwrap_or_else(|| {
                        observations.push(observation);
                        observations.len() - 1
                    });
                indices.push(index);
            }
            println!("{mode} {} {status}", fixture.test);
            rows.push(json!({
                "mode": mode, "binary": fixture.binary, "test": fixture.test,
                "status": status, "executed": row.executed, "problem": problem,
                "observations": indices,
            }));
        }
    }

    let passed = counts.passed > 0 && counts.passed == fixtures.len() * 2;
    if let Some(reason) = &first_problem {
        eprintln!("First problem: {reason}");
    }
    println!(
        "{} executed, {} passed, {} failed, {} unsupported",
        counts.executed, counts.passed, counts.failed, counts.unsupported
    );
    (
        json!({
            "format": "pinch64-driver-report/v1", "os": os,
            "arch": env::consts::ARCH, "package": manifest,
            "timeout_seconds": TIMEOUT.as_secs(), "counts": counts,
            "passed": passed, "first_problem": first_problem,
            "observations": observations, "results": rows,
        }),
        passed,
    )
}

fn main() -> io::Result<ExitCode> {
    let executable = env::current_exe()?;
    let root = executable.parent().unwrap();
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let name = format!("pinch64-driver-{id}.json");
    let mut file = fs::File::create_new(root.join(&name))?;
    let manifest = read_file(&root.join("MANIFEST.json"), LIMIT as u64)
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or(Value::Null);
    let (report, passed) = qualify(root, manifest, &executable);
    serde_json::to_writer_pretty(&mut file, &report)?;
    file.write_all(b"\n")?;
    println!("Review {name} in the unpacked directory before sharing.");
    Ok(if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
