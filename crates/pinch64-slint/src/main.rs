// SPDX-License-Identifier: GPL-3.0-or-later

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod app;
mod awake;
mod contrast;
#[cfg(all(test, slint_inspection))]
mod contrast_tests;
#[cfg(all(test, target_os = "linux"))]
mod dbus_tests;
mod failure;
mod flashing;
#[cfg(all(test, feature = "player"))]
#[path = "../../pinch64-desktop/tests/support/mod.rs"]
mod guest;
mod input;
mod open_with;
mod report;
mod startup;
#[cfg(all(test, slint_inspection))]
mod surface_tests;
mod updates;
mod video;
#[cfg(target_os = "linux")]
mod x11;

use std::panic::{AssertUnwindSafe, catch_unwind};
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

/// The exit status that Rust gives a program whose main thread panics.
const PANICKED: u8 = 101;

fn run(startup: Startup) -> Result<ExitCode, Box<dyn std::error::Error>> {
    #[cfg(windows)]
    app::mouse::windows::install()?;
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

/// Compile the window's shaders with the compiler that Windows includes.
/// wgpu otherwise prefers any `dxcompiler.dll` on `PATH`. With one older
/// than it supports, left there by another program, Direct3D draws no window.
#[cfg(windows)]
fn use_system_shader_compiler() {
    const COMPILER: &str = "WGPU_DX12_COMPILER";
    if std::env::var_os(COMPILER).is_none() {
        // SAFETY: Windows synchronizes access to the environment.
        unsafe { std::env::set_var(COMPILER, "fxc") };
    }
}

fn main() -> ExitCode {
    #[cfg(windows)]
    use_system_shader_compiler();
    let options = match Options::try_parse() {
        Ok(options) => options,
        Err(error) => {
            let _ = error.print();
            // Asking for help is no error.
            if error.use_stderr() {
                failure::command_line(&error.to_string());
            }
            return ExitCode::from(error.exit_code() as u8);
        }
    };
    let startup = match options.resolve() {
        Ok(startup) => startup,
        Err(error) => {
            failure::startup(&error.to_string());
            return ExitCode::FAILURE;
        }
    };
    // Without some libraries, the window system panics as it starts.
    match catch_unwind(AssertUnwindSafe(|| run(startup))) {
        Ok(Ok(code)) => code,
        Ok(Err(error)) => {
            failure::stopped(&error.to_string(), error.is::<slint::PlatformError>());
            ExitCode::FAILURE
        }
        Err(panic) => {
            failure::stopped(failure::panicked(&*panic), false);
            ExitCode::from(PANICKED)
        }
    }
}
