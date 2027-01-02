// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use sha2::{Digest, Sha256};
use std::io::{Cursor, Write};
use std::sync::atomic::AtomicUsize;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "pinch64-library-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(path.join("games")).unwrap();
        Self(path)
    }

    fn games(&self) -> PathBuf {
        self.0.join("games")
    }

    fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.games().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    fn index(&self) -> Index {
        Index::load(&self.0.join("profile"), &self.games())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// An authored image that passes the boot check, with this header revision.
fn game(version: u8) -> Vec<u8> {
    let mut bytes =
        include_bytes!("../../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
    bytes[0x3f] = version;
    bytes.extend([0; 8]);
    bytes
}

fn swapped(mut bytes: Vec<u8>, unit: usize) -> Vec<u8> {
    for group in bytes.chunks_exact_mut(unit) {
        group.reverse();
    }
    bytes
}

fn zip(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in members {
        writer.start_file(*name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// Scan, and count the files that were read.
fn scan(index: &mut Index) -> (Summary, usize) {
    let mut read = 0;
    let summary = index
        .scan(&AtomicBool::new(false), |_, done, _| {
            read += usize::from(done > 0)
        })
        .unwrap();
    (summary, read)
}

fn names(index: &Index) -> Vec<String> {
    let name = |game: &Game| {
        game.path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    index.games().iter().map(name).collect()
}

#[test]
fn one_game_in_any_byte_order_or_zip_is_one_entry_and_revisions_are_not() {
    let scratch = Scratch::new();
    let first = game(0);
    scratch.put("a/Beta.z64", &first);
    scratch.put("b/beta.N64", &swapped(first.clone(), 4));
    scratch.put("beta.v64", &swapped(first.clone(), 2));
    scratch.put(
        "beta.zip",
        &zip(&[("readme.txt", b"hi"), ("x.z64", &first)]),
    );
    scratch.put("alpha.z64", &game(1));
    scratch.put("both.zip", &zip(&[("x.z64", &first), ("y.z64", &game(2))]));
    scratch.put("notes.zip", &zip(&[("readme.txt", b"hi")]));
    scratch.put("broken.z64", b"not a game");
    let mut changed_boot_code = game(3);
    changed_boot_code[0xf80] ^= 1;
    scratch.put("hack.z64", &changed_boot_code);
    scratch.put("ignored.txt", &first);
    let mut index = scratch.index();
    assert_eq!(scan(&mut index), (Summary::default(), 9));
    assert_eq!(names(&index), ["alpha.z64", "Beta.z64", "both.zip"]);
    let games = index.games();
    let digest: [u8; 32] = Sha256::digest(&first).into();
    assert_eq!(games[1].kind, Kind::Game { digest, version: 0 });
    assert!(matches!(games[0].kind, Kind::Game { version: 1, .. }));
    assert_eq!(games[2].kind, Kind::Several);
    assert!(games.iter().all(|game| !game.missing));
}

#[test]
fn a_7z_is_read_as_a_zip_is() {
    let scratch = Scratch::new();
    let one = include_bytes!("../content/fixtures/separate.7z");
    scratch.put("one.7Z", one);
    scratch.put("two.7z", include_bytes!("../content/fixtures/solid.7z"));
    scratch.put("damaged.7z", &one[..100]);
    let mut index = scratch.index();
    let (summary, read) = scan(&mut index);
    assert_eq!((summary, read), (Summary::default(), 3));
    assert_eq!(names(&index), ["one.7Z", "two.7z"]);
    let kinds: Vec<_> = index.games().iter().map(|game| game.kind).collect();
    assert!(matches!(
        kinds[..],
        [Kind::Game { version: 1, .. }, Kind::Several]
    ));
}

#[test]
fn only_new_and_changed_files_are_read_again_even_after_a_restart() {
    let scratch = Scratch::new();
    let profile = scratch.0.join("profile");
    scratch.put("one.z64", &game(1));
    scratch.put("two.z64", &game(2));
    scratch.put("other.zip", b"not a ZIP");
    let mut index = scratch.index();
    assert_eq!(scan(&mut index).1, 3);
    assert_eq!(scan(&mut index).1, 0);
    index.save(&profile).unwrap();
    let mut index = scratch.index();
    assert_eq!(names(&index), ["one.z64", "two.z64"]);
    assert_eq!(scan(&mut index).1, 0);
    // A longer file, a new one, and one that only moved.
    let mut longer = game(3);
    longer.extend([0; 8]);
    scratch.put("one.z64", &longer);
    fs::create_dir(scratch.games().join("sub")).unwrap();
    fs::rename(
        scratch.games().join("two.z64"),
        scratch.games().join("sub/moved.z64"),
    )
    .unwrap();
    assert_eq!(scan(&mut index).1, 2);
    assert_eq!(names(&index), ["moved.z64", "one.z64"]);
    let one = index.games()[1].kind;
    assert!(matches!(one, Kind::Game { version: 3, .. }));
    // The same length at another time is read again too.
    let file = fs::File::options()
        .write(true)
        .open(scratch.games().join("one.z64"))
        .unwrap();
    file.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(5))
        .unwrap();
    assert_eq!(scan(&mut index).1, 1);
}

#[test]
fn an_unplugged_folder_keeps_its_games_and_a_removed_file_leaves() {
    let scratch = Scratch::new();
    for version in 1..=3 {
        scratch.put(&format!("{version}.z64"), &game(version));
    }
    let mut index = scratch.index();
    scan(&mut index);
    fs::remove_file(scratch.games().join("2.z64")).unwrap();
    assert_eq!(scan(&mut index), (Summary::default(), 0));
    assert_eq!(names(&index), ["1.z64", "3.z64"]);

    // The mount point is still there, but empty.
    let away = scratch.0.join("away");
    fs::rename(scratch.games(), &away).unwrap();
    fs::create_dir(scratch.games()).unwrap();
    assert!(scan(&mut index).0.absent);
    assert_eq!(names(&index), ["1.z64", "3.z64"]);
    assert!(index.games().iter().all(|game| game.missing));
    // Or the folder itself is gone.
    fs::remove_dir(scratch.games()).unwrap();
    let before = index.clone();
    let result = index.scan(&AtomicBool::new(false), |_, _, _| {});
    assert!(matches!(result, Err(ScanError::Folder(_))));
    assert_eq!(index, before);
    // Back again, nothing needs reading.
    fs::rename(&away, scratch.games()).unwrap();
    assert_eq!(scan(&mut index), (Summary::default(), 0));
    assert!(index.games().iter().all(|game| !game.missing));
}

#[test]
fn a_renamed_only_game_is_not_an_absent_folder() {
    let scratch = Scratch::new();
    let old = scratch.put("old.z64", &game(1));
    let mut index = scratch.index();
    scan(&mut index);
    fs::rename(old, scratch.games().join("new.z64")).unwrap();
    assert_eq!(scan(&mut index), (Summary::default(), 1));
    assert_eq!(names(&index), ["new.z64"]);
    assert!(!index.games()[0].missing);
}

#[test]
fn a_removed_file_that_was_no_game_is_not_an_absent_folder() {
    let scratch = Scratch::new();
    let other = scratch.put("other.z64", b"not a game");
    let mut index = scratch.index();
    scan(&mut index);
    fs::remove_file(other).unwrap();
    assert_eq!(scan(&mut index), (Summary::default(), 0));
    assert!(index.files.is_empty());
}

#[test]
fn a_folder_past_the_depth_limit_is_reported_and_keeps_no_removed_file() {
    let scratch = Scratch::new();
    scratch.put("1/2/3/4/5/6/7/8/in.z64", &game(1));
    scratch.put("1/2/3/4/5/6/7/8/9/out.z64", &game(2));
    let gone = scratch.put("gone.z64", &game(3));
    let mut index = scratch.index();
    assert!(scan(&mut index).0.partial);
    assert_eq!(names(&index), ["gone.z64", "in.z64"]);
    fs::remove_file(gone).unwrap();
    assert!(scan(&mut index).0.partial);
    assert_eq!(names(&index), ["in.z64"]);
}

/// A link to itself fails for every user, unlike a file without permissions.
#[cfg(unix)]
#[test]
fn a_known_game_that_cannot_be_read_stays() {
    let scratch = Scratch::new();
    let path = scratch.put("one.z64", &game(1));
    scratch.put("two.z64", &game(2));
    let mut index = scratch.index();
    scan(&mut index);
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink("one.z64", &path).unwrap();
    assert!(scan(&mut index).0.partial);
    assert_eq!(names(&index), ["one.z64", "two.z64"]);
    assert!(index.games()[0].missing);
}

/// The drive can go away between the walk and the read.
#[test]
fn a_changed_game_that_goes_away_before_it_is_read_stays() {
    let scratch = Scratch::new();
    let path = scratch.put("one.z64", &game(1));
    let mut index = scratch.index();
    scan(&mut index);
    let known = index.files.clone();
    let mut changed = game(2);
    changed.extend([0; 8]);
    fs::write(&path, &changed).unwrap();
    let summary = index
        .scan(&AtomicBool::new(false), |_, done, _| {
            if done == 0 {
                fs::remove_file(&path).unwrap();
            }
        })
        .unwrap();
    assert!(summary.partial);
    assert_eq!(index.files, known);
    fs::write(&path, &changed).unwrap();
    assert_eq!(scan(&mut index), (Summary::default(), 1));
    assert!(matches!(
        index.games()[0].kind,
        Kind::Game { version: 2, .. }
    ));
}

#[test]
fn a_copy_that_is_there_stands_for_one_that_is_not() {
    let scratch = Scratch::new();
    scratch.put("a.z64", &game(1));
    scratch.put("b.z64", &game(1));
    let mut index = scratch.index();
    scan(&mut index);
    let gone = index.files.get_mut(Path::new("a.z64")).unwrap();
    gone.missing = true;
    let games = index.games();
    assert_eq!(games.len(), 1);
    assert!(games[0].path.ends_with("b.z64") && !games[0].missing);
    index.set_missing();
    assert!(index.games()[0].missing);
}

#[test]
fn a_cancelled_scan_keeps_what_it_finished() {
    let scratch = Scratch::new();
    for version in 1..=4 {
        scratch.put(&format!("{version}.z64"), &game(version));
    }
    let mut index = scratch.index();
    let cancel = AtomicBool::new(false);
    let result = index.scan(&cancel, |_, done, total| {
        assert_eq!(total, 4);
        cancel.store(done == 2, Ordering::Relaxed);
    });
    assert!(matches!(result, Err(ScanError::Cancelled)));
    assert_eq!(names(&index), ["1.z64", "2.z64"]);
    assert_eq!(scan(&mut index).1, 2);
}

#[test]
fn a_damaged_or_foreign_index_is_empty_and_rebuilt() {
    let scratch = Scratch::new();
    let profile = scratch.0.join("profile");
    scratch.put("one.z64", &game(1));
    let mut index = scratch.index();
    scan(&mut index);
    index.save(&profile).unwrap();
    let good = fs::read(profile.join(NAME)).unwrap();
    assert_eq!(scratch.index(), index);
    // Another folder does not use it.
    assert!(
        Index::load(&profile, Path::new("/elsewhere"))
            .files
            .is_empty()
    );
    // The folder ends here, so an index cut there is whole but empty.
    let entries = HEADER.len() + 1 + native_path::encode(&scratch.games()).unwrap().len();
    for length in (0..good.len()).filter(|length| *length != entries) {
        assert!(Index::decode(&good[..length]).is_none(), "{length}");
    }
    let mut newer = good.clone();
    newer[6] += 1;
    let mut foreign = good.clone();
    foreign[7] ^= 1;
    let mut outside = Index::load(&profile, &scratch.games());
    let entry = outside.files.pop_first().unwrap().1;
    outside.files.insert("../one.z64".into(), entry);
    for bytes in [newer, foreign, outside.encode()] {
        fs::write(profile.join(NAME), bytes).unwrap();
        let mut index = scratch.index();
        assert!(index.files.is_empty());
        assert_eq!(scan(&mut index).1, 1);
    }
}

#[cfg(unix)]
#[test]
fn odd_names_and_links_are_safe() {
    use std::os::unix::ffi::OsStrExt;
    let scratch = Scratch::new();
    let odd = scratch.games().join(OsStr::from_bytes(b"\xff.z64"));
    fs::write(&odd, game(1)).unwrap();
    // A link back up would never end if it were followed.
    std::os::unix::fs::symlink(scratch.games(), scratch.games().join("loop")).unwrap();
    std::os::unix::fs::symlink("nowhere", scratch.games().join("dangling.z64")).unwrap();
    let mut index = scratch.index();
    assert_eq!(scan(&mut index), (Summary::default(), 1));
    index.save(&scratch.0.join("profile")).unwrap();
    assert_eq!(scratch.index().games()[0].path, odd);
}

#[test]
fn seeded_reader_partial_library_entry_keeps_the_game() {
    let scratch = Scratch::new();
    let game = scratch.put("one.z64", &game(1));
    let original = fs::read(&game).unwrap();
    let mut index = scratch.index();
    scan(&mut index);
    let good = index.encode();
    let profile = scratch.0.join("profile");
    index.save(&profile).unwrap();
    let path = profile.join(NAME);
    for sample in crate::reader_cases::samples() {
        // Leave part of the entry, past the complete folder header.
        let short = &good[..good.len() - 1 - sample % 32];
        fs::write(&path, short).unwrap();
        let mut recovered = scratch.index();
        assert!(recovered.files.is_empty());
        assert_eq!(scan(&mut recovered).1, 1);
        assert_eq!(recovered, index);
        assert_eq!(fs::read(&path).unwrap(), short);
        assert_eq!(fs::read(&game).unwrap(), original);
    }
}
