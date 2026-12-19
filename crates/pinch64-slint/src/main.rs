// SPDX-License-Identifier: GPL-3.0-or-later

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod app;
mod contrast;
#[cfg(all(test, slint_inspection))]
mod contrast_tests;
mod input;
mod report;
mod startup;
#[cfg(all(test, slint_inspection))]
mod surface_tests;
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

fn run(startup: Startup) -> Result<(), Box<dyn std::error::Error>> {
    let ui = AppWindow::new()?;
    if let Ok(mode) = std::env::var("PINCH64_PSEUDO_LOCALE") {
        pseudolocale(&ui, &mode)?;
    }
    slint::set_xdg_app_id("io.github.boburning.pinch64")?;
    let app = app::Desktop::connect(&ui, startup)?;
    let _contrast = contrast::watch(&ui);
    let result = ui.show().and_then(|()| slint::run_event_loop());
    // The UI is a weak observer. The worker always joins, including when
    // the event loop exits with an error and queued callbacks never run.
    let finished = app::Desktop::finish(app);
    let hidden = ui.hide();
    finished?;
    hidden?;
    Ok(result?)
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
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Pinch64 — {error}");
            if error.is::<slint::PlatformError>() {
                eprintln!("For display problems, restart with SLINT_BACKEND=winit-software.");
            }
            ExitCode::FAILURE
        }
    }
}
