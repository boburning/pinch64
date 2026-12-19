// SPDX-License-Identifier: GPL-3.0-or-later

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod app;
mod input;
mod startup;
mod video;

use std::process::ExitCode;

use clap::Parser;
use slint::ComponentHandle;
use startup::{Options, Startup};

slint::include_modules!();

fn run(startup: Startup) -> Result<(), Box<dyn std::error::Error>> {
    let ui = AppWindow::new()?;
    slint::set_xdg_app_id("io.github.boburning.pinch64")?;
    let app = app::Desktop::connect(&ui, startup)?;
    ui.show()?;
    let result = slint::run_event_loop();
    // The UI is a weak observer. The worker always joins, including when
    // the event loop exits with an error and queued callbacks never run.
    drop(app);
    ui.hide()?;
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
            eprintln!(
                "Pinch64 could not run the player. {error}\nFor display problems, restart with SLINT_BACKEND=winit-software."
            );
            ExitCode::FAILURE
        }
    }
}
