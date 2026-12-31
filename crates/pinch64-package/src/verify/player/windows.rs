// SPDX-License-Identifier: GPL-3.0-or-later
//! Inspect loaded modules in the exact child whose Home window we close.

use super::{Case, Session, command, renderer};
use anyhow::{Context, Result, ensure};
use pinch64_windows::{request_close, visible_window};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs, io,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_BAD_LENGTH, ERROR_NO_MORE_FILES, HWND, INVALID_HANDLE_VALUE},
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    },
};

fn snapshot(pid: u32, until: Instant) -> Result<OwnedHandle> {
    loop {
        // SAFETY: this asks the kernel for a new, caller-owned read-only snapshot.
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid) };
        if raw != INVALID_HANDLE_VALUE {
            // SAFETY: CreateToolhelp32Snapshot returns a unique CloseHandle handle.
            return Ok(unsafe { OwnedHandle::from_raw_handle(raw) });
        }
        // Windows documents ERROR_BAD_LENGTH while a module list changes.
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_BAD_LENGTH as i32) || Instant::now() >= until {
            return Err(err).context("reading player modules");
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn wide(units: &[u16]) -> OsString {
    let n = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    OsString::from_wide(&units[..n])
}

fn installed_runtime(pid: u32, stage: &Path, until: Instant) -> Result<()> {
    let handle = snapshot(pid, until)?;
    let stage = dunce::canonicalize(stage)?;
    let required = crate::runtime::desktop::REQUIRED;
    let mut found = BTreeSet::new();
    let mut item = MODULEENTRY32W {
        dwSize: size_of::<MODULEENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: item has the required size and handle remains live for the loop.
    let mut ok = unsafe { Module32FirstW(handle.as_raw_handle(), &mut item) };
    while ok != 0 {
        let name = wide(&item.szModule).to_string_lossy().to_ascii_lowercase();
        if required.contains(&name.as_str()) {
            let actual = dunce::canonicalize(PathBuf::from(wide(&item.szExePath)))?;
            ensure!(
                item.th32ProcessID == pid
                    && actual.parent() == Some(&stage)
                    && actual
                        .file_name()
                        .is_some_and(|s| s.eq_ignore_ascii_case(&name))
                    && found.insert(name.clone()),
                "expected installed {name}, got {}",
                actual.display()
            );
            println!("Loaded {}", actual.display());
        }
        // SAFETY: same snapshot and writable entry with a valid size.
        ok = unsafe { Module32NextW(handle.as_raw_handle(), &mut item) };
    }
    let err = io::Error::last_os_error();
    if err.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        return Err(err).context("enumerating player modules");
    }
    ensure!(
        found.len() == required.len(),
        "expected installed {required:?}, found {found:?}"
    );
    Ok(())
}

fn opened(player: &mut Session, title: &str, until: Instant) -> Result<(u32, HWND)> {
    let pid = player.running()?;
    loop {
        player.running()?;
        if let Some(window) = visible_window(pid, Some(title))? {
            return Ok((pid, window));
        }
        ensure!(Instant::now() < until, "no {title} window");
        thread::sleep(Duration::from_millis(200));
    }
}

/// Home opens on Direct3D with an unusable `dxcompiler.dll` on `PATH`, as
/// another program can leave there. The runner's software adapter suffices.
fn foreign_shader_compiler(binary: &Path, work: &Path, cwd: &Path) -> Result<()> {
    let dir = work.join("other program");
    fs::create_dir(&dir)?;
    let system = PathBuf::from(std::env::var_os("SystemRoot").context("no SystemRoot")?);
    // A valid library without the compiler's entry point.
    fs::copy(
        system.join("System32/version.dll"),
        dir.join("dxcompiler.dll"),
    )?;
    // First, or a usable copy elsewhere on `PATH` could take its place.
    let mut path = dir.into_os_string();
    path.push(";");
    path.push(std::env::var_os("PATH").unwrap_or_default());
    let mut cmd = command(binary, cwd);
    cmd.args(["--profile", "graphics"])
        .env("SLINT_BACKEND", "winit-femtovg-wgpu")
        .env("SLINT_WGPU_CPU", "1")
        .env("WGPU_BACKEND", "dx12")
        .env("PATH", path);
    let mut player = Session::start(&mut cmd)?;
    let until = Instant::now() + Duration::from_secs(30);
    let (pid, hwnd) = opened(&mut player, "Pinch64", until)?;
    request_close(pid, hwnd)?;
    player.finish(15, 0)?;
    println!("Home opened beside another program's shader compiler");
    Ok(())
}

pub(super) fn run(binary: &Path, work: &Path, staged: bool, choice: Case) -> Result<()> {
    let cwd = work.join("other folder");
    fs::create_dir(&cwd)?;
    let log = cwd.join("slint.log");
    for (case, args, title, code) in [
        (Case::Home, &["--profile", "isolated"][..], "Pinch64", 0),
        (
            Case::Shortcut,
            &["--fulscreen"][..],
            "Pinch64 can’t start",
            2,
        ),
    ] {
        if choice != Case::Both && choice != case {
            continue;
        }
        let mut cmd = command(binary, &cwd);
        if staged && case == Case::Home {
            cmd.stderr(fs::File::create_new(&log)?);
        }
        let mut player = Session::start(cmd.args(args))?;
        let until = Instant::now() + Duration::from_secs(30);
        let (pid, hwnd) = opened(&mut player, title, until)?;
        if staged && case == Case::Home {
            installed_runtime(pid, binary.parent().context("missing stage")?, until)?;
        }
        player.running()?;
        request_close(pid, hwnd)?;
        player.finish(15, code)?;
        if staged && case == Case::Home {
            renderer(&fs::read(&log)?)?;
        }
        println!("{title} closed with exit {code}");
    }
    if choice != Case::Shortcut {
        foreign_shader_compiler(binary, work, &cwd)?;
    }
    Ok(())
}
