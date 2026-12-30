// SPDX-License-Identifier: GPL-3.0-or-later

//! Keep this entry point independent of emulator builds and optional tools.
//! Pass through OS strings, streams and the child status. Cargo owns locating
//! and building the selected executable for this checkout.

use std::{env, ffi::OsString, process::Command};

const HELP: &str = "Usage: cargo xtask <command> [arguments...]

  android      Check Android builds or exercise a local USB diagnostic
  bench        Measure and verify headless benchmarks
  catalog      Check cartridge identities, hardware and pinned upstream tables
  ci           Check workflow results and run repository checks
  doctor       Check prerequisites for a chosen workflow
  hooks        Manage the optional per-clone Codex and Git hooks
  package      Build, check and assemble release artifacts
  program      Prepare program maps, explore inputs and check native execution
  project      Inspect and update Pinch64 issues and Project status
  roms         Write benchmark cartridges or 7-Zip fixtures
  setup        Install the pinned tools for a chosen workflow
  site         Build and check the public static site offline
  skills       Validate agent skills and refresh generated mirrors

Run a command with --help for its options.";

fn main() {
    let mut args = env::args_os().skip(1);
    let task = args.next().unwrap_or_else(|| OsString::from("--help"));
    let package = match task.to_str() {
        Some("-h" | "--help" | "help") => return println!("{HELP}"),
        Some("android") => "pinch64-android-tools",
        Some("bench") => "pinch64-bench",
        Some("catalog") => "pinch64-catalog-check",
        Some("ci") => "pinch64-ci",
        Some("setup" | "doctor" | "skills") => "pinch64-repo",
        Some("roms") => "pinch64-fixtures",
        Some("hooks") => "pinch64-hooks",
        Some("package") => "pinch64-package",
        Some("program") => "pinch64-program",
        Some("project") => "pinch64-project",
        Some("site") => "pinch64-site",
        _ => {
            eprintln!("Unknown task {task:?}\n{HELP}");
            std::process::exit(2)
        }
    };

    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command
        .args(["run", "--locked", "--quiet", "-p", package, "--"])
        .args((package == "pinch64-repo").then_some(task))
        .args(args);
    #[cfg(unix)]
    let error = {
        use std::os::unix::process::CommandExt;
        command.exec()
    };
    #[cfg(not(unix))]
    let error = match command.status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(error) => error,
    };
    eprintln!("Could not run {package} through Cargo: {error}");
    std::process::exit(1)
}
