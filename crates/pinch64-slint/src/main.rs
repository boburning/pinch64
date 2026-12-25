// SPDX-License-Identifier: GPL-3.0-or-later

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod app;
mod awake;
mod contrast;
#[cfg(all(test, slint_inspection))]
mod contrast_tests;
#[cfg(all(test, feature = "player"))]
#[path = "../../pinch64-desktop/tests/support/mod.rs"]
mod guest;
mod input;
mod report;
mod startup;
#[cfg(all(test, slint_inspection))]
mod surface_tests;
mod updates;
mod video;

use std::process::ExitCode;

use clap::Parser;
use slint::ComponentHandle;
use startup::{Options, Startup};

slint::include_modules!();

fn pseudolocale(ui: &AppWindow, mode: &str) -> Result<(), Box<dyn std::error::Error>> {
    if matches!(mode, "long" | "rtl") {
        slint::select_bundled_translation(&format!("pinch64-{mode}"))?;
        ui.global::<Theme>().set_rtl(mode == "rtl");
    }
    Ok(())
}

/// The exit status when a game launched with `--exit-after-game` did not
/// run cleanly. Clap already exits with 2 for a wrong command line.
const GAME_FAILED: u8 = 3;

fn run(startup: Startup) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let ui = AppWindow::new()?;
    if let Ok(mode) = std::env::var("PINCH64_PSEUDO_LOCALE") {
        pseudolocale(&ui, &mode)?;
    }
    slint::set_xdg_app_id("io.github.boburning.pinch64")?;
    let armed = startup.exit_after_game;
    let app = app::Desktop::connect(&ui, startup)?;
    let _contrast = contrast::watch(&ui);
    let result = ui.show().and_then(|()| slint::run_event_loop());
    // The UI is a weak observer. The worker always joins, including when
    // the event loop exits with an error and queued callbacks never run.
    let finished = app::Desktop::finish(app);
    let hidden = ui.hide();
    // A launcher learns of a worker that failed during the game as of any
    // other game that did not run cleanly.
    let failed = match finished {
        Ok(failed) => failed,
        Err(error) if armed => {
            eprintln!("Pinch64 — {error}");
            true
        }
        Err(error) => return Err(error.into()),
    };
    hidden?;
    result?;
    Ok(if failed {
        ExitCode::from(GAME_FAILED)
    } else {
        ExitCode::SUCCESS
    })
}

fn main() -> ExitCode {
    let startup = match Options::parse().resolve() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("Pinch64 — {error}");
            return ExitCode::FAILURE;
        }
    };
    match run(startup) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("Pinch64 — {error}");
            if error.is::<slint::PlatformError>() {
                eprintln!("For display problems, restart with SLINT_BACKEND=winit-software.");
                // A Windows shell launch has no console, and the failed UI
                // may never have created a window. Use a native dialog.
                #[cfg(windows)]
                rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Error)
                    .set_title("Pinch64 display error")
                    .set_description(format!(
                        "{error}\n\n\
                         To try a software-rendered interface, open PowerShell in the folder \
                         containing pinch64.exe and run these two lines.\n\n\
                         $env:SLINT_BACKEND = 'winit-software'\n.\\pinch64.exe\n\n\
                         If you use --profile or --portable, keep that option on the second line. \
                         Games still require Vulkan."
                    ))
                    .show();
            }
            ExitCode::FAILURE
        }
    }
}
