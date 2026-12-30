// SPDX-License-Identifier: GPL-3.0-or-later
//! Probe the actual standalone Linux player under Xvfb with a public guest,
//! a fresh profile and no access to a player's ordinary progress.

use super::{Session, command, renderer};
use crate::{
    guest,
    inputs::{regular_files, sha256},
};
use anyhow::{Context, Result, ensure};
use display::Display;
use std::{
    env,
    fs::{self, OpenOptions},
    io,
    os::unix::{fs::MetadataExt, net::UnixListener},
    path::{Path, PathBuf},
    process::Command,
    thread::sleep,
    time::{Duration, Instant},
};
use xkeysym::key::{Escape, Return, Tab};

mod display;

fn engine() -> String {
    env::var("PINCH64_ENGINE")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "fast".to_owned())
}

fn player(binary: &Path, dir: &Path, output: &str) -> Result<Command> {
    let log = OpenOptions::new()
        .append(true)
        .create(true)
        .open(dir.join(output))?;
    let mut cmd = command(binary, dir);
    // Leave the default unforced. Only an explicit selection should override it.
    if let Ok(value) = env::var("PINCH64_ENGINE")
        && !value.is_empty()
    {
        cmd.env("PINCH64_ENGINE", value);
    }
    cmd.stdout(log.try_clone()?).stderr(log);
    Ok(cmd)
}

fn log_tail(path: &Path) -> String {
    let data = fs::read(path).unwrap_or_default();
    String::from_utf8_lossy(&data[data.len().saturating_sub(2000)..]).into_owned()
}

struct Guest {
    rom: PathBuf,
    save: PathBuf,
    expected: Vec<u8>,
}

impl Guest {
    fn write(folder: &Path, name: &str, profile: &Path) -> Result<Self> {
        let rom = folder.join(name);
        fs::write(&rom, guest::image())?;
        let save = profile.join("saves").join(format!("{}.sav", sha256(&rom)?));
        let mut expected = vec![0xff; 32768];
        expected[..4].copy_from_slice(&guest::SAVED.to_be_bytes());
        Ok(Self {
            rom,
            save,
            expected,
        })
    }

    fn close(&self, session: &mut Session) -> Result<()> {
        session.finish(30, 0)?;
        ensure!(
            fs::read(&self.save)? == self.expected,
            "progress changed on close"
        );
        Ok(())
    }
}

fn check_engine(log: &[u8], expected: &str) -> Result<()> {
    let fast = String::from_utf8_lossy(log)
        .lines()
        .any(|s| s == "The game now runs on the Fast engine");
    ensure!(
        matches!(expected, "accurate" | "fast") && fast == (expected == "fast"),
        "the game did not run on the {expected} engine"
    );
    println!("Observed the {expected} engine");
    Ok(())
}

fn mounted(pid: u32) -> Result<()> {
    let program = fs::read_link(format!("/proc/{pid}/exe"))?;
    let root = program
        .parent()
        .and_then(Path::parent)
        .context("unexpected AppImage executable")?;
    let parent = root.parent().context("missing AppImage mount directory")?;
    ensure!(
        program.ends_with("bin/pinch64") && root.metadata()?.dev() != parent.metadata()?.dev(),
        "the player did not run from a mounted AppImage"
    );
    println!("Observed the player running from the mounted AppImage");
    Ok(())
}

fn boot(display: &Display, binary: &Path, dir: &Path) -> Result<()> {
    let profile = dir.join("profile");
    let guest = Guest::write(dir, "boot.z64", &profile)?;
    let mut session = Session::start(
        player(binary, dir, "boot.log")?
            .arg("--profile")
            .arg(&profile)
            .arg(&guest.rom),
    )?;
    let (window, red) = display.wait(&mut session, Some((&guest.save, &guest.expected)))?;
    if binary.extension().is_some_and(|s| s == "AppImage") {
        mounted(session.running()?)?;
    }
    display.close(window)?;
    guest.close(&mut session)?;
    let data = fs::read(dir.join("boot.log"))?;
    renderer(&data)?;
    check_engine(&data, &engine())?;
    println!(
        "Matched 32 KiB SRAM, observed {:.0}% red and closed normally",
        red * 100.0
    );
    Ok(())
}

fn launcher(display: &Display, binary: &Path, dir: &Path) -> Result<()> {
    let folder = dir.join("Spiele und ゲーム");
    fs::create_dir(&folder)?;
    let profile = dir.join("launcher profile");
    let guest = Guest::write(&folder, "boot game ü.z64", &profile)?;
    let missing = folder.join("missing.z64");
    for case in ["end", "close", "missing"] {
        let mut cmd = player(binary, dir, "launch.log")?;
        cmd.arg("--profile").arg(&profile).arg("--exit-after-game");
        if case == "end" {
            cmd.arg("--fullscreen");
        }
        let mut session = Session::start(cmd.arg(if case == "missing" {
            &missing
        } else {
            &guest.rom
        }))?;
        if case == "missing" {
            let (window, _) = display.wait(&mut session, None)?;
            sleep(Duration::from_secs(2));
            session
                .running()
                .context("player left without showing why the game failed")?;
            display.close(window)?;
            session.finish(30, 3)?;
            continue;
        }
        let (window, _) = display.wait(&mut session, Some((&guest.save, &guest.expected)))?;
        if case == "end" {
            display.focus(window)?;
            display.press(&[Escape])?;
            sleep(Duration::from_millis(1500));
            display.press(&[Tab, Tab, Return])?;
        } else {
            display.close(window)?;
        }
        guest
            .close(&mut session)
            .with_context(|| format!("launcher case {case}"))?;
    }
    println!("End game and window close returned 0. A missing launched game returned 3.");
    Ok(())
}

fn portable_copy(binary: &Path, dest: &Path) -> Result<PathBuf> {
    let dir = binary.parent().context("missing executable directory")?;
    let root = dir.parent().filter(|p| p.join("MANIFEST.json").is_file());
    fs::create_dir(dest)?;
    if dir.ends_with("bin")
        && let Some(root) = root
    {
        for (name, source) in regular_files(root)? {
            let file = dest.join(name);
            fs::create_dir_all(file.parent().unwrap())?;
            fs::copy(source, file)?;
        }
        return Ok(binary.strip_prefix(root)?.into());
    }
    let name = binary.file_name().context("missing player name")?;
    fs::copy(binary, dest.join(name))?;
    Ok(name.into())
}

fn portable(display: &Display, binary: &Path, dir: &Path) -> Result<()> {
    let folder = dir.join("Tragbar é");
    let program = portable_copy(binary, &folder)?;
    fs::write(folder.join("pinch64-portable.txt"), "")?;
    fs::create_dir(folder.join("games"))?;
    let mut guest = Guest::write(
        &folder.join("games"),
        "moved game.z64",
        &folder.join("Pinch64-profile"),
    )?;
    let ordinary = dir.join("ordinary");
    let moved = dir.join("new place/umbenannt ü");
    fs::create_dir(moved.parent().unwrap())?;
    for (root, resume) in [(&folder, false), (&moved, true)] {
        if resume {
            fs::rename(&folder, &moved)?;
            guest.save = moved.join(guest.save.strip_prefix(&folder)?);
            // The guest overwrites only the first word. Keep a witness that
            // only the old game save can supply on the next launch.
            guest.expected[4..].fill(0xa5);
            let mut moved_bytes = guest.expected.clone();
            moved_bytes[..4].fill(0);
            fs::write(&guest.save, moved_bytes)?;
        }
        let mut cmd = player(&root.join(&program), dir, "portable.log")?;
        cmd.env("HOME", &ordinary)
            .env("XDG_DATA_HOME", ordinary.join("data"));
        if !resume {
            cmd.arg(&guest.rom);
        }
        let mut session = Session::start(&mut cmd)?;
        if resume {
            let (window, _) = display.wait(&mut session, None)?;
            sleep(Duration::from_secs(2));
            display.focus(window)?;
            // From Open game to the first recent game below its heading.
            display.press(&[Tab, Tab, Tab, Tab, Return])?;
        }
        let (window, _) = display.wait(&mut session, Some((&guest.save, &guest.expected)))?;
        display.close(window)?;
        guest.close(&mut session)?;
        ensure!(
            !ordinary.join("data/Pinch64").try_exists()?,
            "portable player also used the ordinary profile"
        );
    }
    println!("A portable copy resumed its game from Home after moving its folder");
    Ok(())
}

fn count_requests(bus: &UnixListener, session: &mut Session, expected: i32) -> Result<usize> {
    let until = Instant::now() + Duration::from_secs(30);
    let mut count = 0;
    loop {
        crate::interrupt::check()?;
        // Drain the backlog even after observing exit.
        let exited = session.0.try_wait()?.is_some();
        ensure!(
            Instant::now() < until,
            "player did not exit after a startup failure"
        );
        match bus.accept() {
            Ok(_) => count += 1,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                if exited {
                    break;
                }
                sleep(Duration::from_millis(50));
            }
            Err(err) => return Err(err.into()),
        }
    }
    session.finish(0, expected)?;
    Ok(count)
}

fn failures(binary: &Path, dir: &Path) -> Result<()> {
    let socket = dir.join("bus");
    let bus = UnixListener::bind(&socket)?;
    bus.set_nonblocking(true)?;
    for (case, arg, terminal, exit, requests) in [
        ("wrong option", Some("--nope"), false, 2, 1),
        ("wrong option in terminal", Some("--nope"), true, 2, 0),
        ("no display", None, false, 1, 1),
        ("help", Some("--help"), false, 0, 0),
    ] {
        let mut cmd = player(binary, dir, "failures.log")?;
        cmd.arg("--profile").arg(dir.join("failures")).args(arg);
        cmd.env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={}", socket.display()),
        );
        if arg.is_none() {
            cmd.env_remove("DISPLAY");
        }
        let _controller = if terminal {
            let pty = nix::pty::openpty(None, None)?;
            cmd.stderr(pty.slave);
            Some(pty.master)
        } else {
            None
        };
        let mut session = Session::start(&mut cmd)?;
        let actual = count_requests(&bus, &mut session, exit)
            .with_context(|| format!("startup case {case}"))?;
        ensure!(
            actual == requests,
            "expected {requests} desktop requests for {case}, got {actual}"
        );
    }
    println!("Desktop failure reports, terminal errors and help returned as expected");
    Ok(())
}

pub(super) fn run(binary: &Path, dir: &Path) -> Result<()> {
    let display = Display::open()?;
    boot(&display, binary, dir).with_context(|| log_tail(&dir.join("boot.log")))?;
    launcher(&display, binary, dir).with_context(|| log_tail(&dir.join("launch.log")))?;
    portable(&display, binary, dir).with_context(|| log_tail(&dir.join("portable.log")))?;
    drop(display);
    failures(binary, dir).with_context(|| log_tail(&dir.join("failures.log")))
}

#[test]
fn selected_engine_must_match_the_player_report() {
    let log = b"The game now runs on the Fast engine\n";
    assert!(check_engine(log, "fast").is_ok());
    assert!(check_engine(log, "accurate").is_err());
    assert!(check_engine(b"", "accurate").is_ok());
    assert!(check_engine(b"", "unknown").is_err());
}
