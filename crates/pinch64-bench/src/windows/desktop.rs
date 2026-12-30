// SPDX-License-Identifier: GPL-3.0-or-later

//! A single operator-led run. The child handle pins the process identity
//! from launch to exit. No synthetic keys, global title search or forced exit.

use super::{
    Interval, lease,
    measurement::{self, Controls},
};
use crate::{player, process};
use ::windows::Win32::{
    Foundation::{FILETIME, HANDLE, HWND, WAIT_TIMEOUT},
    System::{
        Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
        Threading::{GetProcessTimes, WaitForSingleObject},
        Variant::VARIANT,
    },
    UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
        TreeScope_Descendants, UIA_ButtonControlTypeId, UIA_InvokePatternId, UIA_NamePropertyId,
    },
};
use anyhow::{Context, Result, ensure};
use pinch64_windows::visible_window;
use serde_json::Value;
use std::{
    io::{self, Write},
    marker::PhantomData,
    os::windows::io::AsRawHandle,
    path::Path,
    process::{Child, Command},
    rc::Rc,
    thread,
    time::{Duration, Instant},
};

struct Apartment(PhantomData<Rc<()>>);

impl Apartment {
    fn enter() -> Result<Self> {
        // SAFETY: this CLI thread has no message pump or apartment. Balance
        // every successful initialization on this thread, including S_FALSE.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        }
        Ok(Self(PhantomData))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: non-Send guard, created before the COM interface owners.
        unsafe {
            CoUninitialize();
        }
    }
}

struct Player<'a> {
    child: &'a Child,
    automation: IUIAutomation,
    window: IUIAutomationElement,
    handle: HWND,
}

struct Action {
    element: IUIAutomationElement,
    pattern: IUIAutomationInvokePattern,
}

fn active(child: &Child) -> Result<()> {
    process::check_running()?;
    // SAFETY: the live Child owns the process handle throughout the wait.
    let state = unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), 0) };
    ensure!(state == WAIT_TIMEOUT, "player exited or cannot be observed");
    Ok(())
}

fn delay(child: &Child, seconds: u32) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(u64::from(seconds));
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        active(child)?;
        thread::sleep(left.min(Duration::from_millis(100)));
    }
    active(child)
}

impl<'a> Player<'a> {
    fn bind(child: &'a Child, _apartment: &'a Apartment) -> Result<Self> {
        active(child)?;
        let handle =
            HWND(visible_window(child.id(), None)?.context("expected one visible player window")?);
        // SAFETY: within the MTA guarded above. UI Automation receives a
        // visible window identifier. COM owns all returned interface pointers.
        unsafe {
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let window = automation.ElementFromHandle(handle)?;
            ensure!(
                window.CurrentProcessId()? as u32 == child.id(),
                "player window changed"
            );
            Ok(Self {
                child,
                automation,
                window,
                handle,
            })
        }
    }

    fn ready(&self, element: &IUIAutomationElement) -> Result<bool> {
        // SAFETY: the COM interfaces stay on the initialized thread. An
        // invalidated element returns an error and can never be invoked.
        unsafe {
            Ok(element.CurrentProcessId()? as u32 == self.child.id()
                && element.CurrentControlType()? == UIA_ButtonControlTypeId
                && element.CurrentIsEnabled()?.as_bool()
                && !element.CurrentIsOffscreen()?.as_bool())
        }
    }
}

impl Controls for Player<'_> {
    type Button = Action;
    fn button(&self, name: &str) -> Result<Action> {
        // SAFETY: Windows copies the scoped name value into the property
        // condition. The search stays within the bound player window.
        let condition = unsafe {
            self.automation
                .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(name))?
        };
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            active(self.child)?;
            // SAFETY: the window and condition interfaces are both live
            // here. A missing or transient element does not qualify.
            let button = unsafe { self.window.FindFirst(TreeScope_Descendants, &condition) };
            if let Ok(element) = button
                && self.ready(&element)?
            {
                // SAFETY: UIA obtains the requested interface using its IID.
                let pattern = unsafe { element.GetCurrentPatternAs(UIA_InvokePatternId)? };
                return Ok(Action { element, pattern });
            }
            thread::sleep(Duration::from_millis(10));
        }
        anyhow::bail!("could not confirm enabled {name} on this player")
    }

    fn focused(&self, action: &Action) -> Result<()> {
        active(self.child)?;
        ensure!(
            visible_window(self.child.id(), None)? == Some(self.handle.0)
                && self.ready(&action.element)?,
            "player window or button changed"
        );
        // SAFETY: read focus through the same live automation instance.
        let pid = unsafe { self.automation.GetFocusedElement()?.CurrentProcessId()? };
        ensure!(pid as u32 == self.child.id(), "player lost focus");
        Ok(())
    }

    fn invoke(&self, action: Action) -> Result<()> {
        // SAFETY: the bound button provided this invocation pattern. The
        // caller rechecks window, PID, button state and focus before use.
        unsafe {
            action.pattern.Invoke()?;
        }
        Ok(())
    }

    fn counter(&self) -> Result<i64> {
        performance_counter()
    }

    fn cpu_100ns(&self) -> Result<u64> {
        process_100ns(self.child)
    }

    fn play(&self, seconds: u32) -> Result<()> {
        delay(self.child, seconds)
    }
}

fn performance_frequency() -> Result<i64> {
    let mut frequency = 0;
    // SAFETY: writable i64, checked for positivity before any actions.
    unsafe {
        QueryPerformanceFrequency(&mut frequency)?;
    }
    Ok(frequency)
}

fn performance_counter() -> Result<i64> {
    let mut counter = 0;
    // SAFETY: writable integer for the Windows performance counter.
    unsafe {
        QueryPerformanceCounter(&mut counter)?;
    }
    Ok(counter)
}

fn process_100ns(child: &Child) -> Result<u64> {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: all four writable outputs are distinct. The child still
    // owns its handle. Add only kernel and user CPU time, in 100 ns.
    unsafe {
        GetProcessTimes(HANDLE(child.as_raw_handle()), created, exited, kernel, user)?;
    }
    cpu_ticks(*kernel, *user)
}

fn cpu_ticks(kernel: FILETIME, user: FILETIME) -> Result<u64> {
    let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    ticks(kernel)
        .checked_add(ticks(user))
        .context("invalid player CPU reading")
}

fn prompt(child: &Child, message: &str) -> Result<()> {
    eprintln!("{message} Press Enter.");
    io::stderr().flush()?;
    ensure!(
        io::stdin().read_line(&mut String::new())? > 0,
        "operator input ended"
    );
    active(child)
}

fn observe(child: &Child, args: &Interval, digest: &str) -> Result<Value> {
    prompt(
        child,
        "Pause at the first marker. Export before.json and close Diagnostics.",
    )?;
    let before = player::read(&args.reports.join("before.json"), 1)?;
    player::paused(&before, digest)?;
    let apartment = Apartment::enter()?;
    let player = Player::bind(child, &apartment)?;
    let frequency = performance_frequency()?;
    eprintln!("Return focus to the paused game. Play starts in five seconds.");
    delay(child, 5)?;
    let sample = measurement::measure(&player, frequency, args.seconds)?;
    prompt(child, "Keep the game paused and export after.json.")?;
    let after = player::read(&args.reports.join("after.json"), 2)?;
    let mut result = serde_json::to_value(&sample)?;
    result["Interval"] =
        player::interval::measure(&before, &after, player::interval::Clock::new(sample.qpc)?)?;
    Ok(result)
}

fn unused(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

pub(super) fn run(args: Interval) -> Result<()> {
    let _lease = lease::acquire(args.wait_seconds)?;
    ensure!(
        args.player.is_file()
            && args
                .player
                .file_name()
                .is_some_and(|f| f.eq_ignore_ascii_case(std::ffi::OsStr::new("pinch64.exe"))),
        "select the installed pinch64.exe"
    );
    ensure!(
        args.reports.is_dir()
            && ["before.json", "after.json"]
                .iter()
                .all(|s| unused(&args.reports.join(s))),
        "use a fresh report pair"
    );
    let digest = process::fingerprint(&args.player)?;
    let executable = std::path::absolute(&args.player)?;
    let mut child = Command::new(executable)
        .arg("--profile")
        .arg(&args.profile)
        .spawn()
        .context("could not launch the installed player")?;
    let result = observe(&child, &args, &digest);
    if let Err(e) = &result {
        eprintln!("Discard this interval. {e}. Check the player and pause manually if necessary.");
    }
    eprintln!("End the session and close the player normally.");
    let status = child.wait().context("waiting for the installed player")?;
    ensure!(status.success(), "player did not exit cleanly");
    process::check_running()?;
    crate::json_report(&result?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, process::Stdio};

    #[test]
    fn windows_clocks_follow_the_held_child_through_exit() -> Result<()> {
        const PROBE: &str = "PINCH64_CLOCK_PROBE";
        if env::var_os(PROBE).is_some() {
            // The parent owns the only writer. Child::wait closes it, even
            // when an earlier observation failed. No display or game needed.
            io::copy(&mut io::stdin(), &mut io::sink())?;
            std::process::exit(43);
        }
        assert!(performance_frequency()? > 0);
        let start = performance_counter()?;
        let mut child = Command::new(env::current_exe()?)
            .args([
                "--exact",
                "windows::desktop::tests::windows_clocks_follow_the_held_child_through_exit",
            ])
            .env(PROBE, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        let live = active(&child);
        let before = process_100ns(&child);
        // Reap before propagating errors. A filter matching no tests
        // would report success, not the signal from the probe.
        let status = child.wait()?;
        assert_eq!(status.code(), Some(43));
        live?;
        assert!(performance_counter()? > start);
        assert!(process_100ns(&child)? >= before?);
        assert!(active(&child).is_err());
        let apartment = Apartment::enter()?;
        assert!(Player::bind(&child, &apartment).is_err());
        Ok(())
    }

    #[test]
    fn both_filetime_halves_count_for_kernel_and_user() -> Result<()> {
        let time = |high, low| FILETIME {
            dwHighDateTime: high,
            dwLowDateTime: low,
        };
        assert_eq!(cpu_ticks(time(2, u32::MAX), time(3, 2))?, 6 * (1 << 32) + 1);
        assert!(cpu_ticks(time(u32::MAX, u32::MAX), time(0, 1)).is_err());
        Ok(())
    }
}
