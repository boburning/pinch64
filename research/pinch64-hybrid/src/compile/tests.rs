// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use std::os::unix::fs::symlink;

const PLAN: &str = "80000000 24020007,0000000d\n";

#[test]
fn refuse_incomplete_or_changed_builds_before_loading() {
    let work = tempfile::tempdir().unwrap();
    for change in [
        "missing", "index", "version", "profile", "link", "code", "short",
    ] {
        let build = write(PLAN, &work.path().join(change)).unwrap();
        let dir = &build.directory;
        let name = &build.batches[0].name;
        let manifest = dir.join(format!("{name}.functions"));
        let library = dir.join(format!("{name}.so"));
        let flip = |path: PathBuf| {
            let mut data = fs::read(&path).unwrap();
            data[0] = if data[0] == b'0' { b'1' } else { b'0' };
            fs::write(path, data).unwrap();
        };
        match change {
            "missing" => fs::remove_file(dir.join("index")).unwrap(),
            "index" => flip(dir.join("index")),
            "version" => flip(manifest),
            "profile" => fs::write(dir.join("profile"), "fast 6\n").unwrap(),
            "link" => {
                let copy = dir.join("copy");
                fs::rename(&library, &copy).unwrap();
                symlink(copy, library).unwrap();
            }
            "code" => flip(library),
            "short" => fs::write(library, []).unwrap(),
            _ => unreachable!(),
        }
        assert!(build.verify().is_err(), "accepted {change}");
    }
}

#[test]
fn refuse_substitution_even_with_consistent_disk_hashes() {
    let work = tempfile::tempdir().unwrap();
    let first = write(PLAN, &work.path().join("first")).unwrap();
    let second = write("80000000 24020009,0000000d\n", &work.path().join("second")).unwrap();
    let a = &first.batches[0];
    let b = &second.batches[0];
    assert_ne!(a.digest, b.digest);

    // Keep the original plan, version, stem and exported F0. Replace its
    // library together with the hash a manifest-only loader would trust.
    let library = first.directory.join(format!("{}.so", a.name));
    fs::copy(second.directory.join(format!("{}.so", b.name)), &library).unwrap();
    let version = first.directory.file_name().unwrap().to_str().unwrap();
    let manifest = format!("{version}\n{PLAN}");
    assert_eq!(sha256_hex(manifest.as_bytes()), a.name);
    let bound = sha256_hex(&fs::read(library).unwrap());
    assert_eq!(bound, b.digest);
    fs::write(
        first.directory.join(format!("{}.functions", a.name)),
        format!("{manifest}{bound}\n"),
    )
    .unwrap();
    assert!(first.verify().is_err());
    assert_eq!(second.verify().unwrap().len(), 1);
}

#[test]
fn refuse_a_resident_image_even_for_the_same_plan() {
    // Simulate dlopen returning the previous image for the same fd path.
    // Both have valid F0s and identical plans. The second invocation must
    // recognize its own image before resolving any functions.
    let first = verified(PLAN).unwrap().pop().unwrap();
    let mut second = verified(PLAN).unwrap();
    second[0].code = first.code;
    let Err(error) = Prepared::load(second) else {
        panic!("accepted an earlier build");
    };
    assert_eq!(error.to_string(), "native library identity mismatch");
}

#[test]
fn missing_export_refuses_the_whole_set() {
    // Simulate a generator omitting F1 in the final library. Both images
    // are unmodified local builds with just F0, and the first resolves.
    let mut batches = verified(PLAN).unwrap();
    let mut last = verified(PLAN).unwrap().pop().unwrap();
    last.functions
        .push(Function::from_line("80000010 24020004").unwrap());
    batches.push(last);
    let Err(error) = Prepared::load(batches) else {
        panic!("accepted a missing entry");
    };
    assert!(error.to_string().contains("F1"), "{error}");
}
