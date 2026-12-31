// SPDX-License-Identifier: GPL-3.0-or-later

//! The workflow owns platform selection, environment, deadlines and steps.
//! These are the steps where successful processes alone cannot prove a pass.

mod linux;
mod native;
mod renderer;
mod windows;
mod workspace;

use anyhow::{Context, Result, ensure};
use pinch64_ci::{
    libtest::{Results, observe},
    passed,
};
use std::{env, process::Command};

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Suite {
    Interpreter,
    Room,
    Hybrid,
    Tools,
    Workspace,
    Player,
    RoomFullDisk,
    RdpImport,
    RdpDispatch,
    RdpSelection,
    HostImport,
    HostMirror,
    Scenes,
    ArmFunctions,
    ArmSweeps,
    CompiledCpu,
    LinuxPlayer,
    LinuxX11,
    WindowsCpu,
    WindowsSlint,
    WindowsBench,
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
            Self::Tools => workspace::tools(),
            Self::Workspace => workspace::run(),
            Self::Player => workspace::player(),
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
            Self::CompiledCpu => native::compiled(),
            Self::LinuxPlayer => linux::player(),
            Self::LinuxX11 => linux::x11(),
            Self::WindowsCpu => windows::cpu(),
            Self::WindowsSlint => windows::slint(),
            Self::WindowsBench => windows::bench(),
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
