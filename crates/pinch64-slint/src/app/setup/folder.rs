// SPDX-License-Identifier: GPL-3.0-or-later

//! Show the profile in the system's file manager.

use std::io;
use std::path::Path;
use std::process::Command;
#[cfg(not(windows))]
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

/// The answer to the last request. Its thread can outlive the window: on some
/// systems the opener runs for as long as the file manager.
#[derive(Default)]
pub(super) struct Opener(Option<Receiver<bool>>);

impl Opener {
    pub(super) fn open(&mut self, folder: &Path, wake: impl Fn() + Send + 'static) {
        let folder = folder.to_owned();
        let (answer, opened) = mpsc::channel();
        self.0 = Some(opened);
        // Without a thread, the answer is that nobody will answer.
        let _ = thread::Builder::new().spawn(move || {
            // It is not there before the first save.
            let done = std::fs::create_dir_all(&folder).and_then(|()| open(&folder));
            let _ = answer.send(done.is_ok());
            wake();
        });
    }

    /// Whether the folder could not be opened, told once.
    pub(super) fn failed(&mut self) -> bool {
        let opened = match self.0.as_ref().map(Receiver::try_recv) {
            None | Some(Err(TryRecvError::Empty)) => return false,
            Some(answer) => answer.unwrap_or(false),
        };
        self.0 = None;
        !opened
    }
}

#[cfg(windows)]
fn open(folder: &Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    // Explorer splits at commas outside quotes, and its exit status says
    // nothing. A folder's name has no quotes.
    let system = std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?;
    let mut quoted = std::ffi::OsString::from("\"");
    quoted.push(folder);
    quoted.push("\"");
    Command::new(Path::new(&system).join("explorer.exe"))
        .raw_arg(quoted)
        .spawn()?;
    Ok(())
}

#[cfg(not(windows))]
fn open(folder: &Path) -> io::Result<()> {
    let status = Command::new("xdg-open")
        .arg(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    match status.success() {
        true => Ok(()),
        false => Err(io::ErrorKind::NotFound.into()),
    }
}

#[cfg(all(test, slint_inspection))]
mod tests {
    use std::time::{Duration, Instant};

    use i_slint_backend_testing::ElementHandle;
    use slint::ComponentHandle;
    use slint::platform::WindowEvent;

    use crate::app::Desktop;
    use crate::startup::Startup;
    use crate::{AppWindow, SetupStatus};

    fn connect(
        profile: &std::path::Path,
        portable: bool,
    ) -> (AppWindow, std::rc::Rc<std::cell::RefCell<Desktop>>) {
        let ui = AppWindow::new().unwrap();
        let startup = Startup {
            profile: profile.to_owned(),
            brand: None,
            game: None,
            portable,
            exit_after_game: false,
            fullscreen: false,
            add_on: None,
        };
        let app = Desktop::connect(&ui, startup).unwrap();
        ui.window().set_size(slint::LogicalSize::new(700., 1800.));
        ui.show().unwrap();
        settle();
        (ui, app)
    }

    fn settle() {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(320));
    }

    fn press(ui: &AppWindow, label: &str) -> String {
        let mut row = ElementHandle::find_by_accessible_label(ui, label)
            .filter(|row| row.accessible_enabled() == Some(true));
        let row = row.next().unwrap_or_else(|| panic!("no {label}"));
        let description = row.accessible_description();
        row.invoke_accessible_default_action();
        settle();
        description.unwrap_or_default().into()
    }

    #[test]
    fn the_player_sees_which_profile_is_used_and_whether_it_works() {
        i_slint_backend_testing::init_no_event_loop();
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a file");
        std::fs::write(&file, "").unwrap();
        let profile = file.join("Pinch64-profile");
        for portable in [true, false] {
            let (ui, app) = connect(&profile, portable);
            let place = super::super::super::recovery::display(&profile);
            let warning = ui.get_settings_warning();
            assert_eq!(warning.contains(&*place), portable, "{warning}");
            press(&ui, "Game setup…");
            assert_eq!(
                (ui.get_setup().profile, ui.get_setup().portable),
                (place.clone(), portable)
            );
            // From Done back to the last row.
            let text = slint::SharedString::from(slint::platform::Key::Backtab);
            for event in [
                WindowEvent::KeyPressed { text: text.clone() },
                WindowEvent::KeyReleased { text },
            ] {
                ui.window().dispatch_event(event);
            }
            settle();
            let told = press(&ui, "Open profile folder");
            assert!(told.contains(&*place));
            assert_eq!(told.contains("Portable"), portable);
            let start = Instant::now();
            while ui.get_setup().status != SetupStatus::FolderFailed {
                assert!(start.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(5));
                app.borrow_mut().observe(&ui, false);
            }
            settle();
            let row = ElementHandle::find_by_accessible_label(&ui, "Open profile folder");
            let told = row.last().unwrap().accessible_description().unwrap();
            assert!(told.contains("Couldn’t open the folder") && told.contains(&*place));
            app.borrow_mut().closing = true;
            drop(Desktop::finish(app));
        }
        let (ui, app) = connect(&folder.path().join("fine"), true);
        assert!(ui.get_settings_warning().is_empty());
        drop(Desktop::finish(app));
        assert!(!folder.path().join("fine").exists());
    }
}
