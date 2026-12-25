// SPDX-License-Identifier: GPL-3.0-or-later

//! These use the real registry, in keys of their own that are gone again
//! afterwards.

use std::cell::RefCell;

use super::*;
use Listed::{Nowhere, Other, This};

/// A part of the registry for one test.
struct Place {
    root: String,
    class: String,
}

impl Place {
    fn new(test: &str) -> Self {
        let class = format!("Pinch64.Test{}.{test}", std::process::id());
        let root = format!(r"Software\{class}");
        Self { root, class }
    }

    fn copy(&self, program: &str) -> Registration {
        let (program, profile) = (Path::new(program), Path::new(r"C:\My games\Pinch64"));
        Registration::at(&self.root, &self.class, KINDS, program, profile, false).unwrap()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        // SAFETY: The name outlives the call. Only this test uses the key.
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&self.root)) };
    }
}

/// Everything below a key that has something.
fn dump(key: &str) -> Vec<String> {
    let output = std::process::Command::new("reg")
        .args(["query", &format!(r"HKCU\{key}"), "/s"])
        .output()
        .unwrap();
    if !output.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let lines = text.lines().map(str::trim).filter(|it| !it.is_empty());
    lines
        .filter(|it| !it.eq_ignore_ascii_case(&format!(r"HKEY_CURRENT_USER\{key}")))
        .map(str::to_owned)
        .collect()
}

fn exists(key: &str) -> bool {
    Key::open(key).is_ok()
}

#[test]
fn it_adds_only_its_own_names_and_takes_them_back() {
    let place = Place::new("Own");
    let this = place.copy(r"C:\Spiele ü\pinch64.exe");
    // Another application has one type, and offers itself for it.
    let other = format!(r"{}\.z64", place.root);
    Key::create(&other).unwrap().set_text("Other.Rom").unwrap();
    Key::create(&format!(r"{other}\OpenWithProgids"))
        .unwrap()
        .set_name("Other.Rom")
        .unwrap();
    let before = dump(&place.root);

    assert_eq!(this.listed(), Nowhere);
    let (done, listed) = this.change_seen(Nowhere, &|_| None);
    assert_eq!((done, listed), (Ok(Done::Unchosen), This));
    let command = format!(r"{}\{}\shell\open\command", place.root, place.class);
    assert_eq!(
        read(&command, "").unwrap().as_deref(),
        Some(r#""C:\Spiele ü\pinch64.exe" --profile "C:\My games\Pinch64" "%1""#)
    );
    // The default of a type is never written.
    assert_eq!(read(&other, "").unwrap().as_deref(), Some("Other.Rom"));
    assert_eq!(read(&format!(r"{}\.n64", place.root), "").unwrap(), None);

    let (done, listed) = this.change_seen(This, &|_| None);
    assert_eq!((done, listed), (Ok(Done::Removed), Nowhere));
    assert_eq!(dump(&place.root), before);
    for gone in [".n64", ".v64"] {
        assert!(!exists(&format!(r"{}\{gone}", place.root)));
    }
}

#[test]
fn a_missing_name_makes_it_another_entry() {
    let place = Place::new("Part");
    let this = place.copy(r"C:\a\pinch64.exe");
    this.change_seen(Nowhere, &|_| None).0.unwrap();
    let kind = HSTRING::from(this.offers(".v64"));
    // SAFETY: Both names outlive the call.
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &kind, &HSTRING::from(&place.class)) }
        .ok()
        .unwrap();
    assert_eq!(this.listed(), Other);
    assert_eq!(this.change_seen(Other, &|_| None).1, This);
}

#[test]
fn the_answer_says_what_opens_the_files() {
    let place = Place::new("Answer");
    let this = place.copy(r"C:\a\pinch64.exe");
    let own = Some(place.class.to_uppercase());
    let other = || Some("Other.Rom".to_owned());
    let picked = || Some(r"Applications\PINCH64.exe".to_owned());
    for (before, now, done) in [
        ([None, None, None], [None, None, None], Ok(Done::Unchosen)),
        (
            [None, None, None],
            [own.clone(), own.clone(), own.clone()],
            Ok(Done::Opens),
        ),
        (
            [None, None, None],
            [own.clone(), None, own.clone()],
            Ok(Done::Unchosen),
        ),
        (
            [other(), None, None],
            [other(), None, own.clone()],
            Ok(Done::Offered),
        ),
        (
            [other(), None, None],
            [own.clone(), None, None],
            Err(Failure::Default),
        ),
        (
            [None, other(), None],
            [None, None, None],
            Err(Failure::Default),
        ),
        // Somebody picked the program by its file.
        (
            [picked(), picked(), picked()],
            [picked(), picked(), picked()],
            Ok(Done::Opens),
        ),
        // An earlier copy had them.
        (
            [own.clone(), None, None],
            [None, None, None],
            Ok(Done::Unchosen),
        ),
    ] {
        let judged = this.judge(&before, &now, [false; 3]);
        assert_eq!(judged, done, "{before:?} {now:?}");
    }
    // It is back, and with it what somebody chose before.
    let (before, now) = ([other(), None, None], [own.clone(), None, None]);
    let judged = |chosen| this.judge(&before, &now, chosen);
    assert_eq!(judged([true, false, false]), Ok(Done::Unchosen));
    assert_eq!(judged([false, true, true]), Err(Failure::Default));
}

#[test]
fn a_lost_default_brings_everything_back() {
    let place = Place::new("Lost");
    let (old, new) = (
        place.copy(r"C:\old\pinch64.exe"),
        place.copy(r"C:\new\pinch64.exe"),
    );
    for earlier in [false, true] {
        if earlier {
            old.change_seen(Nowhere, &|_| None).0.unwrap();
        }
        let (before, seen) = (dump(&place.root), new.listed());
        // As if the new names took the type.
        let asked = RefCell::new(0);
        let (done, listed) = new.change_seen(seen, &|_| {
            *asked.borrow_mut() += 1;
            Some(
                if *asked.borrow() > 3 {
                    "New"
                } else {
                    "Other.Rom"
                }
                .to_owned(),
            )
        });
        assert_eq!((done, listed), (Err(Failure::Default), seen));
        assert_eq!(dump(&place.root), before);
        assert_eq!(old.listed(), if earlier { This } else { Nowhere });
    }
}

#[test]
fn a_partial_entry_comes_back_as_it_was_and_a_failure_leaves_nothing() {
    let place = Place::new("Partial");
    let old = place.copy(r"C:\old\pinch64.exe");
    old.write(&old.command, [true, false, true]).unwrap();
    let before = dump(&place.root);
    let new = place.copy(r"C:\new\pinch64.exe");
    let asked = RefCell::new(0);
    let done = new.change_seen(Other, &|_| {
        *asked.borrow_mut() += 1;
        (*asked.borrow() <= 3).then(|| "Other.Rom".to_owned())
    });
    assert_eq!(done, (Err(Failure::Default), Other));
    assert_eq!(dump(&place.root), before);
    old.remove().unwrap();

    // A type whose key has too long a name can't be written or deleted.
    let mut odd = place.copy(r"C:\new\pinch64.exe");
    odd.kinds[0] = format!(".{}", "x".repeat(300));
    let done = odd.change_seen(Nowhere, &|_| None);
    assert_eq!(done, (Err(Failure::Storage), Nowhere));
    assert_eq!(dump(&place.root), [] as [String; 0]);
}

#[test]
fn a_window_does_not_wait_for_ever() {
    let place = Place::new("Patience");
    let _turn = Turn::take(&place.class, PATIENCE).unwrap();
    std::thread::scope(|scope| {
        let waited = scope.spawn(|| Turn::take(&place.class, 50).is_some());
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

/// Windows' own answer, for types that nobody has.
#[test]
fn windows_lists_it_and_keeps_the_default() {
    let id = std::process::id();
    let kinds = ["a", "b", "c"].map(|it| format!(".pinch64test{id}{it}"));
    let kinds = kinds.each_ref().map(String::as_str);
    let class = format!("Pinch64.Test{id}.Shell");
    let other = format!("Pinch64.Test{id}.Other");
    struct Clean(Vec<String>);
    impl Drop for Clean {
        fn drop(&mut self) {
            for key in &self.0 {
                let key = HSTRING::from(format!(r"{CLASSES}\{key}"));
                // SAFETY: The name outlives the call. Only this test uses it.
                let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &key) };
            }
            changed();
        }
    }
    let mut keys: Vec<_> = kinds.iter().map(|it| it.to_string()).collect();
    keys.extend([class.clone(), other.clone()]);
    let _clean = Clean(keys);
    let program = std::env::current_exe().unwrap();
    let profile = std::env::temp_dir();
    let this = Registration::at(CLASSES, &class, kinds, &program, &profile, false).unwrap();

    assert_eq!(kinds.map(default), [const { None }; 3]);
    let (done, listed) = this.change(Nowhere);
    eprintln!("nobody has them: {done:?}, {:?}", kinds.map(default));
    // It is the only one, so Windows takes it.
    assert_eq!(done, Ok(Done::Opens));
    assert_eq!(listed, This);
    assert_eq!(this.change(This), (Ok(Done::Removed), Nowhere));
    assert_eq!(kinds.map(default), [const { None }; 3]);

    // Another application has them all.
    let text = |key: &str, text: &str| {
        Key::create(&format!(r"{CLASSES}\{key}"))
            .unwrap()
            .set_text(text)
    };
    let command = format!("\"{}\" \"%1\"", program.display());
    text(&format!(r"{other}\shell\open\command"), &command).unwrap();
    for kind in kinds {
        text(kind, &other).unwrap();
    }
    // Later it also offers itself, as Microsoft recommends.
    for named in [false, true] {
        if named {
            for kind in kinds {
                Key::create(&format!(r"{CLASSES}\{kind}\OpenWithProgids"))
                    .unwrap()
                    .set_name(&other)
                    .unwrap();
            }
        }
        changed();
        assert_eq!(
            kinds.map(default),
            [const { None }; 3].map(|_: Option<()>| Some(other.clone()))
        );
        let done = this.change(Nowhere);
        assert_eq!(
            done,
            (Ok(Done::Offered), This),
            "{named} {:?}",
            kinds.map(default)
        );
        assert_eq!(default(kinds[0]), Some(other.clone()));
        assert_eq!(this.change(This), (Ok(Done::Removed), Nowhere));
        assert_eq!(default(kinds[0]), Some(other.clone()));
    }
}
