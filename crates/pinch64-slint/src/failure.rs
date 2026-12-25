// SPDX-License-Identifier: GPL-3.0-or-later

//! Say why Pinch64 can't start or stopped. Whoever started it from an icon
//! sees no terminal, and it would seem that nothing happened.

use std::any::Any;
use std::io::Write;

#[cfg(target_os = "linux")]
mod linux;

const CANNOT_START: &str = "Pinch64 can’t start";

/// X11's libraries are looked for only when the window opens.
/// Keep this in step with tools/package/PLAYER.md.
const LIBRARIES: &str = "\
A system library is missing. Install these, then start Pinch64 again.\n\
Debian and Ubuntu: libx11-6 libx11-xcb1 libxcursor1 libxi6 libxkbcommon-x11-0\n\
Fedora: libX11 libX11-xcb libXcursor libXi libxkbcommon-x11";

#[cfg(windows)]
const DISPLAY: &str = "\
To try a software-rendered interface, open PowerShell in the folder \
containing pinch64.exe and run these two lines.\n\n\
$env:SLINT_BACKEND = 'winit-software'\n.\\pinch64.exe\n\n\
If you use --profile or --portable, keep that option on the second line. \
Games still require Vulkan.";
#[cfg(not(windows))]
const DISPLAY: &str = "\
To try a software-rendered interface, start Pinch64 in a terminal with \
SLINT_BACKEND=winit-software in front of the command. Games still require Vulkan.";

/// The command line is wrong. Clap has told the terminal.
pub fn command_line(error: &str) {
    let error = error.trim_end();
    show(
        CANNOT_START,
        &format!("{error}\n\nCheck the shortcut or launcher that starts Pinch64."),
    );
}

/// There is no profile to start with.
pub fn startup(error: &str) {
    print(&format!("Pinch64 — {error}"));
    show(CANNOT_START, error);
}

/// The player ended with this, before or after its window opened.
pub fn stopped(error: &str, display: bool) {
    let (title, advice) = advice(error, display);
    print(&format!("Pinch64 — {error}"));
    if advice == LIBRARIES {
        print(advice);
        // A notification can be cut off after a few lines.
        return show(title, &format!("{advice}\n\n{error}"));
    }
    if display {
        print("For display problems, restart with SLINT_BACKEND=winit-software.");
    }
    show(title, format!("{error}\n\n{advice}").trim_end());
}

/// Without a terminal, this can fail. The desktop is told all the same.
fn print(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

fn advice(error: &str, display: bool) -> (&'static str, &'static str) {
    let missing = ["xlib's shared libraries", "libxkbcommon"];
    if cfg!(target_os = "linux") && missing.iter().any(|it| error.contains(it)) {
        (CANNOT_START, LIBRARIES)
    } else if display {
        ("Pinch64 display error", DISPLAY)
    } else {
        ("Pinch64 stopped", "")
    }
}

/// What a panic said.
pub fn panicked(panic: &(dyn Any + Send)) -> &str {
    let text = panic.downcast_ref::<String>().map(String::as_str);
    text.or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("Unknown error")
}

#[cfg(target_os = "linux")]
fn show(title: &str, text: &str) {
    // Somebody reads the terminal. A log or an icon's lost output is no such
    // thing.
    if !std::io::IsTerminal::is_terminal(&std::io::stderr()) {
        linux::notify(title, text);
    }
}

/// The program has no console, also when a terminal starts it.
#[cfg(windows)]
fn show(title: &str, text: &str) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(title)
        .set_description(text)
        .show();
}

#[cfg(not(any(target_os = "linux", windows)))]
fn show(_: &str, _: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_advice_fits_the_problem() {
        // What winit says without libXcursor and without libxkbcommon-x11.
        for (error, display) in [
            ("Failed to load one of xlib's shared libraries", true),
            ("Library libxkbcommon-x11.so could not be loaded.", false),
        ] {
            let missing = advice(error, display).1 == LIBRARIES;
            assert_eq!(missing, cfg!(target_os = "linux"), "{error}");
        }
        for error in [
            "No screens found",
            "The wayland library could not be loaded",
        ] {
            assert_eq!(advice(error, true).1, DISPLAY);
        }
        assert_eq!(advice("Worker failed", false), ("Pinch64 stopped", ""));
    }

    #[test]
    fn the_guide_names_the_same_libraries() {
        let guide = include_str!("../../../tools/package/PLAYER.md");
        for system in ["Debian and Ubuntu: ", "Fedora: "] {
            let packages = |text: &'static str| {
                let line = text.lines().find_map(|it| it.split_once(system));
                line.unwrap().1.trim_matches('`')
            };
            // The guide's list begins with what the window doesn't need.
            assert!(packages(guide).ends_with(packages(LIBRARIES)), "{system}");
        }
    }

    #[test]
    fn a_panic_says_what_it_said() {
        let said = |run: fn()| {
            let panic = std::panic::catch_unwind(run).unwrap_err();
            panicked(&*panic).to_owned()
        };
        assert_eq!(said(|| panic!("plain")), "plain");
        assert_eq!(said(|| panic!("with {}", 1)), "with 1");
    }
}
