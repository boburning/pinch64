// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;

use super::*;

/// GLib's side of a desktop, as measured with 2.80: the choice first, then
/// this account's indexed entry, then the system's. An entry counts only
/// while its program is there.
#[derive(Default)]
struct Desk {
    system: &'static str,
    chosen: RefCell<String>,
    indexed: RefCell<bool>,
    /// The programs that exist.
    programs: &'static [&'static str],
    calls: RefCell<Vec<String>>,
    broken: &'static str,
    error: Option<io::ErrorKind>,
    folder: RefCell<PathBuf>,
}

impl Desk {
    fn new(system: &'static str) -> Self {
        Self {
            system,
            programs: &["/apps/pinch64", "/apps/newer/pinch64"],
            ..Self::default()
        }
    }

    fn run(&self, name: &str, arguments: &[&str]) -> io::Result<String> {
        let call = format!("{name} {}", arguments.join(" "));
        self.calls.borrow_mut().push(call.clone());
        if !self.broken.is_empty() && call == self.broken {
            return Err(self.error.unwrap_or(io::ErrorKind::Other).into());
        }
        match (name, arguments) {
            ("gio", ["mime", TYPE]) => {
                let entry = fs::read_to_string(self.folder.borrow().join(ENTRY));
                let ours = *self.indexed.borrow()
                    && entry.is_ok_and(|it| {
                        let program = it.lines().find_map(|it| it.strip_prefix("TryExec="));
                        self.programs.contains(&program.unwrap())
                    });
                let mut entries: Vec<&str> = Vec::new();
                entries.extend(ours.then_some(ENTRY));
                entries.extend(Some(self.system).filter(|it| !it.is_empty()));
                let chosen = self.chosen.borrow();
                let default = entries.iter().find(|it| **it == *chosen);
                Ok(match default.or(entries.first()) {
                    None => format!("No default applications for “{TYPE}”\n"),
                    Some(default) => format!(
                        "Default application for “{TYPE}”: {default}\nRegistered applications:\n\t{}\n",
                        entries.join("\n\t")
                    ),
                })
            }
            ("gio", ["mime", TYPE, entry]) => {
                *self.chosen.borrow_mut() = (*entry).to_owned();
                Ok(String::new())
            }
            ("update-desktop-database", [folder]) => {
                *self.folder.borrow_mut() = PathBuf::from(folder);
                *self.indexed.borrow_mut() = Path::new(folder).join(ENTRY).exists();
                Ok(String::new())
            }
            _ => panic!("{call}"),
        }
    }

    fn change(&self, registration: &Registration, add: bool) -> Result<Done, Failure> {
        registration.change_with(add, &|name, arguments| self.run(name, arguments))
    }
}

fn registration(data: &Path, program: &str) -> Registration {
    let profile = Path::new("/home/me/.local/share/Pinch64");
    let config = data.join("config");
    Registration::at(data, &config, Path::new(program), profile, false).unwrap()
}

fn files(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for path in entries.map(|it| it.unwrap().path()) {
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[test]
fn adding_makes_it_open_and_removing_leaves_no_file() {
    let data = tempfile::tempdir().unwrap();
    let this = registration(data.path(), "/apps/pinch64");
    let desk = Desk::new("");
    assert_eq!(this.listed(), Listed::Nowhere);
    assert_eq!(desk.change(&this, true), Ok(Done::Opens));
    assert_eq!(this.listed(), Listed::This);
    // Nobody chose a default, so none is written down.
    assert_eq!(*desk.chosen.borrow(), "");
    assert_eq!(files(data.path()).len(), 2);
    // Another copy sees it, and can take over or take it back.
    let other = registration(data.path(), "/apps/newer/pinch64");
    assert_eq!(other.listed(), Listed::Other);
    assert_eq!(desk.change(&other, true), Ok(Done::Opens));
    assert_eq!(this.listed(), Listed::Other);
    assert_eq!(desk.change(&this, false), Ok(Done::Removed));
    assert_eq!(other.listed(), Listed::Nowhere);
    assert_eq!(files(data.path()), [] as [PathBuf; 0]);
    assert!(!*desk.indexed.borrow());
    // Once more changes nothing.
    assert_eq!(desk.change(&this, false), Ok(Done::Removed));
}

#[test]
fn another_application_stays_the_default() {
    let data = tempfile::tempdir().unwrap();
    let this = registration(data.path(), "/apps/pinch64");
    let desk = Desk::new("other.desktop");
    assert_eq!(desk.change(&this, true), Ok(Done::Offered));
    assert_eq!(*desk.chosen.borrow(), "other.desktop");
    // Again there is nothing to write down.
    desk.calls.take();
    assert_eq!(desk.change(&this, true), Ok(Done::Offered));
    let pin = format!("gio mime {TYPE} other.desktop");
    assert!(!desk.calls.borrow().contains(&pin));
    assert_eq!(desk.change(&this, false), Ok(Done::Removed));
    let now = handlers(&|name, arguments| desk.run(name, arguments)).unwrap();
    assert_eq!(now.default.as_deref(), Some("other.desktop"));
    assert!(!now.listed);
}

#[test]
fn a_newer_copy_keeps_whichever_default_there_is() {
    // The old copy is gone, and another application has taken its place.
    for chosen in [false, true] {
        let data = tempfile::tempdir().unwrap();
        let old = registration(data.path(), "/apps/gone/pinch64");
        write(&old.applications, ENTRY, &old.entry).unwrap();
        let desk = Desk::new("other.desktop");
        let new = registration(data.path(), "/apps/newer/pinch64");
        if chosen {
            // Somebody chose the old copy over it.
            let lines = format!("[Default Applications]\n{TYPE}={ENTRY};other.desktop;\n");
            write(&data.path().join("config"), "mimeapps.list", &lines).unwrap();
            *desk.chosen.borrow_mut() = ENTRY.to_owned();
        }
        let done = if chosen { Done::Opens } else { Done::Offered };
        assert_eq!(desk.change(&new, true), Ok(done));
        assert_eq!(new.listed(), Listed::This);
    }
}

#[test]
fn only_a_choice_of_the_default_counts_as_one() {
    let data = tempfile::tempdir().unwrap();
    let this = registration(data.path(), "/apps/pinch64");
    assert!(!this.chosen());
    for (text, chosen) in [
        (format!("[Default Applications]\n{TYPE}={ENTRY}\n"), true),
        (
            format!("[Default Applications]\na/b=c\n{TYPE} = {ENTRY} ; x\n"),
            true,
        ),
        (format!("[Default Applications]\n{TYPE}=x;{ENTRY}\n"), false),
        (
            format!("[Default Applications]\n\n[Added Associations]\n{TYPE}={ENTRY}\n"),
            false,
        ),
    ] {
        write(&data.path().join("config"), "mimeapps.list", &text).unwrap();
        assert_eq!(this.chosen(), chosen, "{text}");
    }
}

#[test]
fn a_failure_leaves_everything_as_it_was() {
    use io::ErrorKind::{NotFound, Other};
    let pin = "gio mime application/x-n64-rom other.desktop";
    let ask = "gio mime application/x-n64-rom";
    for (broken, error, failure) in [
        (ask, NotFound, Failure::Tools),
        (ask, Other, Failure::Storage),
        (pin, Other, Failure::Default),
    ] {
        let data = tempfile::tempdir().unwrap();
        let this = registration(data.path(), "/apps/pinch64");
        let mut desk = Desk {
            broken,
            error: Some(error),
            ..Desk::new("other.desktop")
        };
        assert_eq!(desk.change(&this, true), Err(failure), "{broken}");
        assert_eq!(files(data.path()), [] as [PathBuf; 0], "{broken}");
        assert_eq!(*desk.chosen.borrow(), "", "{broken}");
        assert!(!*desk.indexed.borrow());

        // Another copy keeps its place.
        desk.broken = "";
        let other = registration(data.path(), "/apps/newer/pinch64");
        desk.change(&other, true).unwrap();
        desk.broken = broken;
        desk.chosen.take();
        // It opens them now, so there is no default to keep.
        let done = desk.change(&this, true);
        if broken == pin {
            assert_eq!(done, Ok(Done::Opens));
        } else {
            assert_eq!(done, Err(failure), "{broken}");
            assert_eq!(other.listed(), Listed::This, "{broken}");
        }
    }
    // Without the index, no file manager would find the entry.
    let data = tempfile::tempdir().unwrap();
    let this = registration(data.path(), "/apps/pinch64");
    for (error, failure) in [(NotFound, Failure::Tools), (Other, Failure::Storage)] {
        let done = this.change_with(true, &|name, _| {
            if name == "gio" {
                return Ok(String::new());
            }
            assert_eq!(name, "update-desktop-database");
            Err(error.into())
        });
        assert_eq!(done, Err(failure));
        assert_eq!(files(data.path()), [] as [PathBuf; 0]);
    }
    // An entry that the desktop doesn't take is no success.
    let desk = Desk {
        programs: &[],
        ..Desk::new("")
    };
    assert_eq!(desk.change(&this, true), Err(Failure::Refused));
    assert_eq!(files(data.path()), [] as [PathBuf; 0]);
}

/// Each case once more with GLib and desktop-file-utils themselves, where
/// they are installed, in folders of its own.
#[test]
fn the_real_tools_agree() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let at = |name: &str| root.join(name);
    let run = |name: &str, arguments: &[&str]| {
        let output = Command::new(name)
            .args(arguments)
            .env("LC_ALL", "C.UTF-8")
            .env_remove("LANGUAGE")
            .env_remove("XDG_CURRENT_DESKTOP")
            .env("HOME", root)
            .env("XDG_DATA_HOME", at("data"))
            .env("XDG_CONFIG_HOME", at("config"))
            .env("XDG_CONFIG_DIRS", at("none"))
            .env("XDG_DATA_DIRS", at("system"))
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ));
        }
        Ok(String::from_utf8(output.stdout).unwrap())
    };
    let missing = |name: &str| {
        run(name, &["--version"]).is_err_and(|it| it.kind() == io::ErrorKind::NotFound)
    };
    if missing("gio") || missing("update-desktop-database") {
        eprintln!("skipped: gio or update-desktop-database is not installed");
        return;
    }
    let program = |name: &str| {
        use std::os::unix::fs::PermissionsExt;
        let path = at(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let copy = |name: &str| {
        let (data, config) = (at("data"), at("config"));
        Registration::at(&data, &config, &program(name), &at("my profile"), false).unwrap()
    };
    let default = || handlers(&run).unwrap().default;
    // As GLib sees another emulator, whose program is in quotes.
    let system = |name: &str| {
        let program = program("bin/other emulator");
        let text = format!(
            "[Desktop Entry]\nType=Application\nName=Other\nExec=\"{}\" %f\nMimeType={TYPE};\n",
            program.display()
        );
        write(&at("system/applications"), name, &text).unwrap();
        let folder = at("system/applications");
        run("update-desktop-database", &[folder.to_str().unwrap()]).unwrap();
    };

    // Nothing else opens them. The folder has all that needs an escape.
    let first = copy("v1 \"q\" $H 100% \\z `b` ü/pinch64");
    assert_eq!(first.change_with(true, &run), Ok(Done::Opens));
    assert_eq!(default().as_deref(), Some(ENTRY));
    assert!(!at("config/mimeapps.list").exists());

    // It is deleted, another emulator comes, then a newer copy.
    fs::remove_file(at("v1 \"q\" $H 100% \\z `b` ü/pinch64")).unwrap();
    system("beta.desktop");
    assert_eq!(default().as_deref(), Some("beta.desktop"));
    let second = copy("v2/pinch64");
    assert_eq!(second.listed(), Listed::Other);
    assert_eq!(second.change_with(true, &run), Ok(Done::Offered));
    assert_eq!(default().as_deref(), Some("beta.desktop"));
    assert_eq!(second.change_with(false, &run), Ok(Done::Removed));
    assert_eq!(default().as_deref(), Some("beta.desktop"));

    // A choice among several stays, and its file isn't written again.
    system("alpha.desktop");
    fs::write(
        at("config/mimeapps.list"),
        format!("[Added Associations]\n{TYPE}=beta.desktop;\n"),
    )
    .unwrap();
    let before = fs::read(at("config/mimeapps.list")).unwrap();
    assert_eq!(default().as_deref(), Some("beta.desktop"));
    assert_eq!(second.change_with(true, &run), Ok(Done::Offered));
    assert_eq!(default().as_deref(), Some("beta.desktop"));
    assert_eq!(fs::read(at("config/mimeapps.list")).unwrap(), before);
    second.change_with(false, &run).unwrap();

    // Where the choice can't be written, nothing changes.
    fs::remove_dir_all(at("config")).unwrap();
    fs::write(at("config"), "in the way").unwrap();
    assert_eq!(default().as_deref(), Some("alpha.desktop"));
    assert_eq!(second.change_with(true, &run), Err(Failure::Default));
    assert_eq!(default().as_deref(), Some("alpha.desktop"));
    assert_eq!(second.listed(), Listed::Nowhere);
    fs::remove_file(at("config")).unwrap();

    // Whoever chose an earlier copy gets the newer one.
    second.change_with(true, &run).unwrap();
    run("gio", &["mime", TYPE, ENTRY]).unwrap();
    fs::remove_file(at("v2/pinch64")).unwrap();
    assert_eq!(default().as_deref(), Some("alpha.desktop"));
    let third = copy("v3/pinch64");
    assert_eq!(third.change_with(true, &run), Ok(Done::Opens));
    assert_eq!(default().as_deref(), Some(ENTRY));
    // Taking it back ends that choice.
    third.change_with(false, &run).unwrap();
    assert_eq!(default().as_deref(), Some("alpha.desktop"));
    assert_eq!(third.change_with(true, &run), Ok(Done::Offered));
    assert_eq!(default().as_deref(), Some("alpha.desktop"));
    third.change_with(false, &run).unwrap();

    // An entry that somebody left in the same folder counts only once the
    // folder is indexed, and doesn't become the default by that.
    fs::remove_dir_all(at("config")).unwrap();
    let text = fs::read_to_string(at("system/applications/alpha.desktop")).unwrap();
    write(&at("data/applications"), "mine.desktop", &text).unwrap();
    assert_eq!(default().as_deref(), Some("alpha.desktop"));
    assert_eq!(third.change_with(true, &run), Ok(Done::Offered));
    assert_eq!(default().as_deref(), Some("alpha.desktop"));
    third.change_with(false, &run).unwrap();

    // Somebody took it out of "Open with".
    let removed = format!("[Removed Associations]\n{TYPE}={ENTRY};\n");
    write(&at("config"), "mimeapps.list", &removed).unwrap();
    assert_eq!(third.change_with(true, &run), Err(Failure::Refused));
    assert_eq!(third.listed(), Listed::Nowhere);
}

#[test]
fn a_window_never_acts_on_what_another_one_changed() {
    let data = tempfile::tempdir().unwrap();
    let a = registration(data.path(), "/apps/pinch64");
    let b = registration(data.path(), "/apps/newer/pinch64");
    let desk = Desk::new("");
    let change = |window: &Registration, seen| {
        window.change_seen(seen, &|name, arguments| desk.run(name, arguments))
    };
    use Listed::{Nowhere, Other, This};
    // Both looked when there was nothing.
    assert_eq!(change(&a, Nowhere), (Ok(Done::Opens), This));
    assert_eq!(change(&b, Nowhere), (Err(Failure::Changed), Other));
    assert_eq!(a.listed(), This);
    // Now the other one knows, and takes over.
    assert_eq!(change(&b, Other), (Ok(Done::Opens), This));
    // The first still offers to stop, but this isn't its entry any more.
    desk.calls.take();
    assert_eq!(change(&a, This), (Err(Failure::Changed), Other));
    assert_eq!(b.listed(), This);
    assert_eq!(*desk.calls.borrow(), [] as [String; 0]);
    // And after it is gone altogether.
    assert_eq!(change(&b, This), (Ok(Done::Removed), Nowhere));
    assert_eq!(change(&a, Other), (Err(Failure::Changed), Nowhere));
    assert_eq!(files(data.path()), [] as [PathBuf; 0]);
}

#[test]
fn a_window_waits_for_the_change_of_another_one() {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    for fails in [false, true] {
        let data = tempfile::tempdir().unwrap();
        let folder = data.path();
        let a = registration(folder, "/apps/pinch64");
        let (begun, done) = (AtomicBool::new(false), AtomicBool::new(false));
        std::thread::scope(|scope| {
            let second = scope.spawn(|| {
                while !begun.load(SeqCst) {
                    std::thread::yield_now();
                }
                let b = registration(folder, "/apps/newer/pinch64");
                let desk = Desk::new("");
                let answer = b.change_seen(Listed::Nowhere, &|name, arguments| {
                    assert!(done.load(SeqCst), "not its turn");
                    desk.run(name, arguments)
                });
                assert!(done.load(SeqCst), "not its turn");
                answer
            });
            let desk = Desk::new("");
            let first = a.change_seen(Listed::Nowhere, &|name, arguments| {
                let last = a.listed() == Listed::This && name == "gio";
                if last {
                    // The second has long come by now.
                    begun.store(true, SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    assert!(!second.is_finished());
                    if fails {
                        // Nothing but the way back follows.
                        done.store(true, SeqCst);
                        return Err(io::ErrorKind::Other.into());
                    }
                    done.store(true, SeqCst);
                }
                desk.run(name, arguments)
            });
            let second = second.join().unwrap();
            if fails {
                assert_eq!(first, (Err(Failure::Storage), Listed::Nowhere));
                // The way back came first and took nothing from it.
                assert_eq!(second, (Ok(Done::Opens), Listed::This));
                assert_eq!(a.listed(), Listed::Other);
            } else {
                assert_eq!(first, (Ok(Done::Opens), Listed::This));
                assert_eq!(second, (Err(Failure::Changed), Listed::Other));
                assert_eq!(a.listed(), Listed::This);
            }
        });
    }
}

#[test]
fn the_way_back_spares_a_newer_entry() {
    // Where the folder has no locks, another copy can come in between.
    for earlier in [false, true] {
        let data = tempfile::tempdir().unwrap();
        let this = registration(data.path(), "/apps/pinch64");
        let newer = registration(data.path(), "/apps/newer/pinch64");
        if earlier {
            let old = registration(data.path(), "/apps/gone/pinch64");
            write(&old.applications, ENTRY, &old.entry).unwrap();
        }
        let desk = Desk::new("");
        let done = this.change_with(true, &|name, arguments| {
            if name == "gio" && this.listed() == Listed::This {
                write(&newer.applications, ENTRY, &newer.entry).unwrap();
                return Err(io::ErrorKind::Other.into());
            }
            desk.run(name, arguments)
        });
        assert_eq!(done, Err(Failure::Storage));
        assert_eq!(newer.listed(), Listed::This);
    }
}

#[test]
fn an_entry_from_somebody_else_is_never_touched() {
    let data = tempfile::tempdir().unwrap();
    let this = registration(data.path(), "/apps/pinch64");
    let desk = Desk::new("");
    let entry = this.folder().join(ENTRY);
    fs::create_dir_all(this.folder()).unwrap();
    fs::write(&entry, "[Desktop Entry]\nName=Mine\n").unwrap();
    // Ours, but kept elsewhere by whoever made the link.
    let kept = data.path().join("kept");
    fs::write(&kept, &this.entry).unwrap();
    for link in [false, true] {
        if link {
            fs::remove_file(&entry).unwrap();
            std::os::unix::fs::symlink(&kept, &entry).unwrap();
        }
        let before = fs::read(&entry).unwrap();
        for add in [true, false] {
            assert_eq!(desk.change(&this, add), Err(Failure::Storage));
        }
        assert_eq!(fs::read(&entry).unwrap(), before);
        assert_eq!(this.listed(), Listed::Other);
    }
    assert_eq!(*desk.calls.borrow(), [] as [String; 0]);
}

#[test]
fn the_entry_names_the_program_and_the_profile_in_use() {
    let line = |program: &str, profile: &str, portable, key: &str| {
        let text = entry(Path::new(program), Path::new(profile), portable).unwrap();
        let line = text.lines().find_map(|it| it.strip_prefix(key));
        line.unwrap().to_owned()
    };
    let exec = |program, profile, portable| line(program, profile, portable, "Exec=");
    // Also the usual one: a marker beside the program could choose another.
    let home = "/home/me/.local/share/Pinch64";
    assert_eq!(
        exec("/apps/pinch64", home, false),
        "/apps/pinch64 --profile /home/me/.local/share/Pinch64 %f"
    );
    assert_eq!(
        exec("/apps/Spiele ü/pinch64", "/data/my pinch", false),
        r#""/apps/Spiele ü/pinch64" --profile "/data/my pinch" %f"#
    );
    assert_eq!(
        exec("/usb/pinch64", "/usb/Pinch64-profile", true),
        "/usb/pinch64 --portable %f"
    );
    // Escaped for the argument, then for the value. A percent sign is a
    // field code otherwise, and hides the program from GLib.
    assert_eq!(
        exec("/a$b/100%", "/p", false),
        r#"env "/a\\$b/100%%" --profile /p %f"#
    );
    assert_eq!(
        exec(r"/a\b", "/50%", false),
        r#""/a\\\\b" --profile /50%% %f"#
    );
    assert_eq!(line(r"/a\b 100%", "/p", false, "TryExec="), r"/a\\b 100%");

    use std::os::unix::ffi::OsStrExt;
    for odd in [&b"/a\nExec=b"[..], b"/a\xff"] {
        let odd = Path::new(std::ffi::OsStr::from_bytes(odd));
        assert_eq!(entry(odd, Path::new("/p"), false), None);
        assert_eq!(entry(Path::new("/a"), odd, false), None);
    }
    // `env` would take it for a variable.
    assert_eq!(entry(Path::new("/a=b/100%"), Path::new("/p"), false), None);
    assert!(entry(Path::new("/a=b"), Path::new("/p=50%"), false).is_some());
}

#[test]
fn it_opens_the_same_types_as_the_packaged_entry() {
    let packaged = include_str!("../../../../../tools/package/appimage/pinch64.desktop");
    let own = entry(Path::new("/a"), Path::new("/p"), false).unwrap();
    for key in [
        "Name=",
        "Comment=",
        "StartupWMClass=",
        "Categories=",
        "MimeType=",
    ] {
        let line = |text: &str| {
            let line = text.lines().find(|it| it.starts_with(key));
            line.unwrap().to_owned()
        };
        assert_eq!(line(&own), line(packaged));
    }
}
