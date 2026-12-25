// SPDX-License-Identifier: GPL-3.0-or-later

//! These use the real registry, in keys of their own that are gone again
//! afterwards.

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{ASSOC_FILTER_NONE, SHAssocEnumHandlers};

use super::*;
use Listed::{Nowhere, Other, This};

/// A part of the registry for one test.
struct Place(String);

impl Place {
    fn new(test: &str) -> Self {
        let root = format!(r"Software\Pinch64.Test{}.{test}", std::process::id());
        // Something of another program, which must stay.
        let other = format!(r"{root}\Applications\other.exe\SupportedTypes");
        Key::create(&other).unwrap().set_text(".z64", "").unwrap();
        let kind = Key::create(&format!(r"{root}\.z64")).unwrap();
        kind.set_text("", "Other.Rom").unwrap();
        Self(root)
    }

    fn copy(&self, program: &str) -> Registration {
        let (program, profile) = (Path::new(program), Path::new(r"C:\My games\Pinch64"));
        Registration::at(&self.0, KINDS, program, profile, false).unwrap()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        // SAFETY: The name outlives the call. Only this test uses the key.
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&self.0)) };
    }
}

/// Everything below a key that has something.
fn dump(key: &str) -> Vec<String> {
    let output = std::process::Command::new("reg")
        .args(["query", &format!(r"HKCU\{key}"), "/s"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let lines = text.lines().map(str::trim).filter(|it| !it.is_empty());
    lines.map(str::to_owned).collect()
}

#[test]
fn it_adds_only_its_own_key_and_takes_it_back() {
    let place = Place::new("Own");
    let this = place.copy(r"C:\Spiele ü\pinch64.exe");
    let before = dump(&place.0);

    assert_eq!(this.listed(), Nowhere);
    let (done, listed) = this.change_seen(Nowhere, &|_| None);
    assert_eq!((done, listed), (Ok(Done::Unchosen), This));
    let key = format!(r"{}\Applications\pinch64.exe", place.0);
    let value = |below: &str, name| read(&format!(r"{key}{below}"), name).unwrap();
    assert_eq!(
        value(r"\shell\open\command", "").as_deref(),
        Some(r#""C:\Spiele ü\pinch64.exe" --profile "C:\My games\Pinch64" "%1""#)
    );
    assert_eq!(value("", "FriendlyAppName").as_deref(), Some("Pinch64"));
    let after = dump(&place.0);
    assert!(before.iter().all(|it| after.contains(it)));
    let added = after
        .iter()
        .filter(|it| it.starts_with("HKEY") && !before.contains(it));
    assert!(added.clone().count() > 0);
    // Nothing at the types themselves.
    for it in added {
        assert!(it.contains(r"\Applications\pinch64.exe"), "{it}");
    }

    let (done, listed) = this.change_seen(This, &|_| None);
    assert_eq!((done, listed), (Ok(Done::Removed), Nowhere));
    assert_eq!(dump(&place.0), before);
}

/// Windows makes such a key when somebody picks the program by its file.
#[test]
fn a_key_without_the_types_is_another_entry() {
    let place = Place::new("Part");
    let this = place.copy(r"C:\a\pinch64.exe");
    let command = format!(r"{}\Applications\pinch64.exe\shell\open\command", place.0);
    for text in [r#""C:\a\pinch64.exe" "%1""#, &this.command] {
        Key::create(&command).unwrap().set_text("", text).unwrap();
        assert_eq!(this.listed(), Other);
        assert_eq!(this.change_seen(Other, &|_| None).1, This);
        this.remove().unwrap();
    }
}

#[test]
fn the_answer_says_what_opens_the_files() {
    let place = Place::new("Answer");
    let this = place.copy(r"C:\a\pinch64.exe");
    let (own, other) = (Some(r"applications\PINCH64.exe"), Some("Other.Rom"));
    for (defaults, done) in [
        ([None, None, None], Done::Unchosen),
        ([own, own, own], Done::Opens),
        ([own, None, own], Done::Unchosen),
        ([other, None, own], Done::Offered),
        ([own, own, other], Done::Offered),
    ] {
        let ask = |kind: &str| {
            let at = KINDS.iter().position(|it| *it == kind).unwrap();
            defaults[at].map(str::to_owned)
        };
        assert_eq!(this.answer(&ask), done, "{defaults:?}");
    }
}

#[test]
fn a_failure_brings_the_earlier_entry_back() {
    let place = Place::new("Failure");
    let old = place.copy(r"C:\old\pinch64.exe");
    let mut new = place.copy(r"C:\new\pinch64.exe");
    // The registry has no names as long as this.
    new.kinds[2] = format!(".{}", "x".repeat(20_000));
    let before = dump(&place.0);
    let done = new.change_seen(Nowhere, &|_| None);
    assert_eq!(done, (Err(Failure::Storage), Nowhere));
    assert_eq!(dump(&place.0), before);

    old.write(&old.command, [true, false, false]).unwrap();
    let before = dump(&place.0);
    let done = new.change_seen(Other, &|_| None);
    assert_eq!(done, (Err(Failure::Storage), Other));
    assert_eq!(dump(&place.0), before);
}

#[test]
fn a_window_does_not_wait_for_ever() {
    let place = Place::new("Patience");
    let _turn = Turn::take(&place.0, PATIENCE).unwrap();
    std::thread::scope(|scope| {
        let waited = scope.spawn(|| Turn::take(&place.0, 50).is_some());
        assert!(!waited.join().unwrap());
    });
}

#[test]
fn a_window_never_acts_on_what_another_one_changed() {
    let place = Place::new("Windows");
    let (a, b) = (
        place.copy(r"C:\a\pinch64.exe"),
        place.copy(r"C:\b\pinch64.exe"),
    );
    let change = |window: &Registration, seen| window.change_seen(seen, &|_| None);
    assert_eq!(change(&a, Nowhere), (Ok(Done::Unchosen), This));
    assert_eq!(change(&b, Nowhere), (Err(Failure::Changed), Other));
    assert_eq!(change(&b, Other), (Ok(Done::Unchosen), This));
    // The first still offers to stop, but this isn't its entry any more.
    assert_eq!(change(&a, This), (Err(Failure::Changed), Other));
    assert_eq!(b.listed(), This);
    assert_eq!(change(&b, This), (Ok(Done::Removed), Nowhere));
    assert_eq!(change(&a, Other), (Err(Failure::Changed), Nowhere));
}

#[test]
fn a_window_waits_for_the_change_of_another_one() {
    use std::sync::mpsc;
    let place = Place::new("Turns");
    let (a, b) = (
        place.copy(r"C:\a\pinch64.exe"),
        place.copy(r"C:\b\pinch64.exe"),
    );
    std::thread::scope(|scope| {
        let (begun, begin) = mpsc::channel();
        let second = scope.spawn(move || {
            // Also ends if the first one never gets there.
            begin.recv().ok()?;
            Some(b.change_seen(Nowhere, &|_| None))
        });
        let first = a.change_seen(Nowhere, &|_| {
            if begun.send(()).is_ok() && a.listed() == This {
                // The second has long come by now.
                std::thread::sleep(std::time::Duration::from_millis(100));
                assert!(!second.is_finished());
            }
            None
        });
        drop(begun);
        let second = second.join().unwrap();
        assert_eq!(first, (Ok(Done::Unchosen), This));
        assert_eq!(second, Some((Err(Failure::Changed), Other)));
    });
}

#[test]
fn a_command_names_the_program_and_the_profile_in_use() {
    let line =
        |program, profile, portable| command(Path::new(program), Path::new(profile), portable);
    assert_eq!(
        line(r"C:\a\pinch64.exe", r"D:\Pinch64-profile", true).as_deref(),
        Some(r#""C:\a\pinch64.exe" --portable "%1""#)
    );
    // The last backslash must not escape the quote.
    assert_eq!(
        line(r"C:\a b\pinch64.exe", r"D:\", false).as_deref(),
        Some(r#""C:\a b\pinch64.exe" --profile "D:\\" "%1""#)
    );
    assert_eq!(
        program(r#""C:\a b\pinch64.exe" --portable "%1""#),
        r"C:\a b\pinch64.exe"
    );
    // Explorer would put something else in its place.
    assert_eq!(line(r"C:\100%1\pinch64.exe", r"D:\", false), None);
    assert_eq!(line(r"C:\a\pinch64.exe", r"D:\50%", false), None);
}

/// The programs that Windows has under "Open with" for a type.
fn offered(kind: &str) -> Vec<String> {
    let mut found = Vec::new();
    // SAFETY: The names and places outlive the calls, and each path is freed
    // once.
    unsafe {
        let Ok(all) = SHAssocEnumHandlers(&HSTRING::from(kind), ASSOC_FILTER_NONE) else {
            return found;
        };
        loop {
            let mut next = [None];
            let _ = all.Next(&mut next, None);
            let [Some(handler)] = next else {
                return found;
            };
            if let Ok(path) = handler.GetName() {
                found.push(path.to_string().unwrap());
                CoTaskMemFree(Some(path.0.cast()));
            }
        }
    }
}

/// Windows' own answers, for types that nobody else has.
#[test]
fn windows_lists_it_and_keeps_the_default() {
    let id = std::process::id();
    let kinds = ["a", "b", "c"].map(|it| format!(".pinch64test{id}{it}"));
    let kinds = kinds.each_ref().map(String::as_str);
    let other = format!("Pinch64.Test{id}.Other");
    // With a name of its own, so that it leaves everything else alone.
    let folder = std::env::temp_dir().join(format!("pinch64-test{id}"));
    let program = folder.join(format!("pinch64-test{id}.exe"));
    struct Clean(Vec<String>, std::path::PathBuf);
    impl Drop for Clean {
        fn drop(&mut self) {
            // Explorer notes there what it opened a type with.
            let notes = r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts";
            for key in &self.0 {
                for parent in [CLASSES, notes] {
                    let key = HSTRING::from(format!(r"{parent}\{key}"));
                    // SAFETY: The name outlives the call. Only this test uses
                    // it.
                    let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &key) };
                }
            }
            changed();
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }
    let this = Registration::at(CLASSES, kinds, &program, &folder, false).unwrap();
    let mut keys: Vec<_> = kinds.iter().map(|it| it.to_string()).collect();
    keys.extend([this.name.clone(), other.clone()]);
    let _clean = Clean(keys, folder.clone());
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let is_offered = || {
        kinds.map(|kind| {
            let ours = |it: &String| Path::new(it).file_name() == program.file_name();
            offered(kind).iter().any(ours)
        })
    };

    // Nobody has them, so somebody has to choose.
    assert_eq!(kinds.map(default), [const { None }; 3]);
    assert_eq!(is_offered(), [false; 3]);
    assert_eq!(this.change(Nowhere), (Ok(Done::Unchosen), This));
    assert_eq!(is_offered(), [true; 3]);
    assert_eq!(this.change(This), (Ok(Done::Removed), Nowhere));
    assert_eq!(is_offered(), [false; 3]);

    // Another application has them. It leaves a file beside the one it opens.
    let text = |key: &str, name: &str, text: &str| {
        let key = Key::create(&format!(r"{CLASSES}\{key}")).unwrap();
        key.set_text(name, text).unwrap();
    };
    let command = r#"cmd.exe /c echo opened>"%1.opened""#;
    text(&format!(r"{other}\shell\open\command"), "", command);
    for kind in kinds {
        text(kind, "", &other);
    }
    // Later it also offers itself, as Microsoft recommends.
    for named in [false, true] {
        if named {
            for kind in kinds {
                text(&format!(r"{kind}\OpenWithProgids"), &other, "");
            }
        }
        changed();
        let theirs = [const { None }; 3].map(|_: Option<()>| Some(other.clone()));
        assert_eq!(kinds.map(default), theirs);
        assert_eq!(this.change(Nowhere), (Ok(Done::Offered), This), "{named}");
        assert_eq!(kinds.map(default), theirs);
        assert_eq!(is_offered(), [true; 3]);
        // Without a question, as a double-click would. Windows can name the
        // other one as the default and still ask.
        for kind in kinds {
            let file = folder.join(format!("game{named}{kind}"));
            std::fs::write(&file, "").unwrap();
            let started = std::process::Command::new("cmd")
                .args(["/c", "start", ""])
                .arg(&file)
                .status()
                .unwrap();
            let opened = folder.join(format!("game{named}{kind}.opened"));
            let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !opened.exists() && std::time::Instant::now() < end {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            assert!(opened.exists(), "{named} {kind} {started}");
        }
        assert_eq!(this.change(This), (Ok(Done::Removed), Nowhere));
        assert_eq!(kinds.map(default), theirs);
        assert_eq!(is_offered(), [false; 3]);
    }
}
