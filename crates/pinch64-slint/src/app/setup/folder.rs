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
    run("xdg-open", folder)
}

#[cfg(not(windows))]
fn run(program: &str, folder: &Path) -> io::Result<()> {
    let status = Command::new(program)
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
pub mod tests {
    use std::time::{Duration, Instant};

    use i_slint_backend_testing::ElementHandle;
    use slint::ComponentHandle;
    use slint::platform::WindowEvent;

    use crate::app::Desktop;
    use crate::startup::Startup;
    use crate::{AppWindow, SetupPage, SetupStatus};

    pub fn connect(
        profile: &std::path::Path,
        portable: bool,
        game: Option<std::path::PathBuf>,
    ) -> (AppWindow, std::rc::Rc<std::cell::RefCell<Desktop>>) {
        let ui = AppWindow::new().unwrap();
        let startup = Startup {
            profile: profile.to_owned(),
            brand: None,
            game,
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

    pub fn press(ui: &AppWindow, label: &str) -> String {
        let mut row = ElementHandle::find_by_accessible_label(ui, label)
            .filter(|row| row.accessible_enabled() == Some(true));
        let row = row.next().unwrap_or_else(|| panic!("no {label}"));
        let description = row.accessible_description();
        row.invoke_accessible_default_action();
        settle();
        description.unwrap_or_default().into()
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_is_open_if_the_system_says_so() {
        let folder = std::path::Path::new("/");
        assert!(super::run("true", folder).is_ok());
        assert!(super::run("false", folder).is_err());
        assert!(super::run("pinch64-no-such-program", folder).is_err());
    }

    #[test]
    fn a_copied_profile_can_move_after_one_portable_start() {
        use pinch64_player::{Played, Recent};
        i_slint_backend_testing::init_no_event_loop();
        let folder = tempfile::tempdir().unwrap();
        let [app, moved] = ["app", "moved"].map(|name| folder.path().join(name));
        let profile = app.join(pinch64_player::PORTABLE_PROFILE);
        let ordinary = folder.path().join("Pinch64");
        let game = |root: &std::path::Path| Played {
            member: None,
            transfers: Default::default(),
            path: root.join("a.z64"),
            digest: None,
            patched: None,
            add_on: None,
        };
        Recent::add(&ordinary, &game(&app)).unwrap();
        pinch64_player::save_folder(&ordinary, &app, None).unwrap();
        std::fs::create_dir_all(&profile).unwrap();
        for file in ["recent.bin", "library-folder.bin"] {
            std::fs::copy(ordinary.join(file), profile.join(file)).unwrap();
        }
        let (_ui, app_window) = connect(&profile, true, None);
        drop(Desktop::finish(app_window));
        std::fs::rename(&app, &moved).unwrap();
        let profile = moved.join(pinch64_player::PORTABLE_PROFILE);
        assert_eq!(Recent::load(&profile).unwrap().games(), [game(&moved)]);
        let roms = pinch64_player::load_folder(&profile).unwrap();
        assert_eq!(roms, Some(moved));
    }

    #[test]
    fn the_player_sees_which_profile_is_used_and_whether_it_works() {
        i_slint_backend_testing::init_no_event_loop();
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a file");
        std::fs::write(&file, "").unwrap();
        let profile = file.join("Pinch64-profile");
        for portable in [true, false] {
            let (ui, app) = connect(&profile, portable, None);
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
            while !ui.get_setup().folder_failed {
                assert!(start.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(5));
                app.borrow_mut().observe(&ui, false);
            }
            settle();
            let row = ElementHandle::find_by_accessible_label(&ui, "Open profile folder");
            let told = row.last().unwrap().accessible_description().unwrap();
            assert!(told.contains("Couldn’t open the profile folder") && told.contains(&*place));

            // It can fail while the player chooses a file, whose answer
            // still counts.
            {
                let mut desktop = app.borrow_mut();
                let key = ui.get_setup().key;
                let desktop = &mut *desktop;
                let open = crate::SetupAction::OpenCheats;
                assert!(
                    desktop
                        .setup
                        .begin_launch(&desktop.view, open, key)
                        .is_some()
                );
                desktop.observe(&ui, false);
                let key = ui.get_setup().key;
                let (answer, opened) = std::sync::mpsc::channel();
                answer.send(false).unwrap();
                desktop.setup.folder.0 = Some(opened);
                desktop.observe(&ui, false);
                assert_eq!(ui.get_setup().status, SetupStatus::Choosing);
                assert!(ui.get_setup().folder_failed);
                // A new key would take the focus to a receipt that shows.
                assert_eq!(ui.get_setup().key, key);
                assert!(desktop.setup.finish_launch(&desktop.view, &Ok(Some(()))));
                desktop.observe(&ui, false);
                assert_eq!(ui.get_setup().page, SetupPage::Closed);
                // The next visit starts anew.
                assert!(desktop.setup.open(&desktop.view));
                desktop.observe(&ui, false);
                assert!(!ui.get_setup().folder_failed);
            }
            app.borrow_mut().closing = true;
            drop(Desktop::finish(app));
        }
        let (ui, app) = connect(&folder.path().join("fine"), true, None);
        assert!(ui.get_settings_warning().is_empty());
        drop(Desktop::finish(app));
        assert!(!folder.path().join("fine").exists());
        // A game that was named at the start hides Home, so it says it once.
        for (portable, told) in [(true, true), (false, false)] {
            let game = folder.path().join("game.z64");
            let (ui, app) = connect(&profile, portable, Some(game));
            let mut desktop = app.borrow_mut();
            desktop.view.phase = pinch64_player::Phase::Playing;
            desktop.notice = None;
            desktop.warn_unwritable(&ui);
            if told {
                let notice = desktop.notice.as_ref().unwrap();
                assert_eq!(notice.text, ui.get_settings_warning());
                // An existing saves folder can still work when creating
                // new files in the profile itself is denied.
                assert!(notice.text.contains("Saving may fail."));
                assert_eq!(notice.brief, "Saving may fail. Check the profile folder.");
            }
            assert_eq!(desktop.notice.take().is_some(), told);
            desktop.warn_unwritable(&ui);
            assert!(desktop.notice.is_none());
            desktop.view.phase = pinch64_player::Phase::Home;
            drop(desktop);
            drop(Desktop::finish(app));
        }
    }
}
