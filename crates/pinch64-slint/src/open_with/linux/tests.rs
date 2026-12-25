// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;

use super::*;

/// A desktop whose tools work as measured with xdg-utils 1.1.3, GLib 2.80 and
/// desktop-file-utils 0.27: the chosen default first, then this account's
/// indexed entry, then the system's.
#[derive(Default)]
struct Desk {
    system: &'static str,
    chosen: RefCell<String>,
    indexed: RefCell<bool>,
    calls: RefCell<Vec<String>>,
    broken: &'static str,
    error: Option<io::ErrorKind>,
}

impl Desk {
    fn run(&self, name: &str, arguments: &[&str]) -> io::Result<String> {
        let call = format!("{name} {}", arguments.join(" "));
        self.calls.borrow_mut().push(call.clone());
        if !self.broken.is_empty() && call.starts_with(self.broken) {
            return Err(self.error.unwrap_or(io::ErrorKind::Other).into());
        }
        Ok(match (name, arguments) {
            ("xdg-mime", ["query", "default", TYPE]) => {
                let chosen = self.chosen.borrow();
                if !chosen.is_empty() {
                    chosen.clone()
                } else if *self.indexed.borrow() {
                    ENTRY.to_owned()
                } else {
                    self.system.to_owned()
                }
            }
            ("xdg-mime", ["default", entry, TYPE]) => {
                *self.chosen.borrow_mut() = (*entry).to_owned();
                String::new()
            }
            ("update-desktop-database", [folder]) => {
                *self.indexed.borrow_mut() = Path::new(folder).join(ENTRY).exists();
                String::new()
            }
            _ => panic!("{call}"),
        })
    }

    fn change(&self, registration: &Registration, add: bool) -> Result<Done, Failure> {
        registration.change_with(add, &|name, arguments| self.run(name, arguments))
    }
}

fn registration(data: &Path, program: &str) -> Registration {
    let usual = Path::new("/home/me/.local/share/Pinch64");
    Registration::at(data, Path::new(program), usual, false, usual).unwrap()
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
    let desk = Desk::default();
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
    let desk = Desk {
        system: "other.desktop",
        ..Desk::default()
    };
    assert_eq!(desk.change(&this, true), Ok(Done::Offered));
    // Before the entry can take its place.
    let calls = desk.calls.take();
    assert_eq!(calls[1], format!("xdg-mime default other.desktop {TYPE}"));
    assert!(calls[2].starts_with("update-desktop-database "));
    assert_eq!(desk.change(&this, false), Ok(Done::Removed));
    let query = ["query", "default", TYPE];
    assert_eq!(desk.run("xdg-mime", &query).unwrap(), "other.desktop");
}

#[test]
fn a_failure_leaves_everything_as_it_was() {
    use io::ErrorKind::{NotFound, Other};
    for (broken, error, failure) in [
        ("xdg-mime query", NotFound, Failure::Tools),
        ("xdg-mime default", Other, Failure::Default),
        ("update-desktop-database", NotFound, Failure::Tools),
        ("update-desktop-database", Other, Failure::Storage),
    ] {
        let data = tempfile::tempdir().unwrap();
        let this = registration(data.path(), "/apps/pinch64");
        let mut desk = Desk {
            system: "other.desktop",
            broken,
            error: Some(error),
            ..Desk::default()
        };
        assert_eq!(desk.change(&this, true), Err(failure), "{broken}");
        assert_eq!(files(data.path()), [] as [PathBuf; 0], "{broken}");
        assert_eq!(this.listed(), Listed::Nowhere);

        // Another copy keeps its place.
        desk.broken = "";
        let other = registration(data.path(), "/apps/older/pinch64");
        desk.change(&other, true).unwrap();
        desk.broken = broken;
        assert_eq!(desk.change(&this, true), Err(failure), "{broken}");
        assert_eq!(other.listed(), Listed::This, "{broken}");
    }
    // Where the desktop has no default, some versions report an error.
    let data = tempfile::tempdir().unwrap();
    let desk = Desk {
        broken: "xdg-mime query",
        ..Desk::default()
    };
    let this = registration(data.path(), "/apps/pinch64");
    assert_eq!(desk.change(&this, true), Ok(Done::Offered));
}

#[test]
fn an_entry_from_somebody_else_is_never_touched() {
    let data = tempfile::tempdir().unwrap();
    let this = registration(data.path(), "/apps/pinch64");
    let desk = Desk::default();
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
    let usual = Path::new("/home/me/.local/share/Pinch64");
    let line = |program: &str, profile: &Path, portable, key: &str| {
        let text = entry(Path::new(program), profile, portable, usual).unwrap();
        let line = text.lines().find_map(|it| it.strip_prefix(key));
        line.unwrap().to_owned()
    };
    let exec = |program, profile, portable| line(program, Path::new(profile), portable, "Exec=");
    let home = "/home/me/.local/share/Pinch64";
    assert_eq!(exec("/apps/pinch64", home, false), "/apps/pinch64 %f");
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
    assert_eq!(exec("/a$b/100%", home, false), r#"env "/a\\$b/100%%" %f"#);
    assert_eq!(exec(r"/a\b", home, false), r#""/a\\\\b" %f"#);
    assert_eq!(line(r"/a\b 100%", usual, false, "TryExec="), r"/a\\b 100%");

    use std::os::unix::ffi::OsStrExt;
    for odd in [&b"/a\nExec=b"[..], b"/a\xff"] {
        let odd = Path::new(std::ffi::OsStr::from_bytes(odd));
        assert_eq!(entry(odd, usual, false, usual), None);
        assert_eq!(entry(Path::new("/a"), odd, false, usual), None);
    }
}

#[test]
fn it_opens_the_same_types_as_the_packaged_entry() {
    let packaged = include_str!("../../../../../tools/package/appimage/pinch64.desktop");
    let usual = Path::new("/p");
    let own = entry(Path::new("/a"), usual, false, usual).unwrap();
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
