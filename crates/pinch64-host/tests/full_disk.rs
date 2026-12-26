// SPDX-License-Identifier: GPL-3.0-or-later

//! The profile save writer on a filesystem that really runs out of space.
//! CI mounts a small tmpfs for this test; see docs/TESTING.md.
#![cfg(target_os = "linux")]

use pinch64_host::{
    SaveHistory, WriteStateError, create_owned_state, previous_save_name, replace_owned_state,
    swap_owned_states,
};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const SAVE: usize = 32 * 1024;
const PAGE: u64 = 4096;
const SMALL: u64 = 256 * 1024;

/// Refuse anything but a small, empty tmpfs, so a wrong path cannot fill a
/// real disk, and a page size that would change the space arithmetic.
fn check_small_tmpfs(root: &Path) {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: sysconf takes no pointers.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    assert_eq!(page, PAGE as libc::c_long, "this test assumes 4 KiB pages");
    let path = std::ffi::CString::new(root.as_os_str().as_bytes()).unwrap();
    let mut stats = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: a NUL-terminated path and a buffer of the right type.
    assert_eq!(
        unsafe { libc::statfs(path.as_ptr(), stats.as_mut_ptr()) },
        0
    );
    // SAFETY: statfs succeeded, so it initialized the buffer.
    let stats = unsafe { stats.assume_init() };
    assert_eq!(stats.f_type, libc::TMPFS_MAGIC, "not a tmpfs");
    #[allow(
        clippy::unnecessary_cast,
        reason = "statfs field widths vary by target"
    )]
    let size = stats.f_blocks as u64 * stats.f_bsize as u64;
    assert!(size <= SMALL, "the tmpfs holds {size} bytes, over {SMALL}");
    assert!(fs::read_dir(root).unwrap().next().is_none(), "not empty");
}

/// Fill the filesystem, then give back `free` bytes. tmpfs allocates whole
/// pages, so up to two more pages may stay free.
fn leave_free(filler: &Path, free: u64) {
    let mut file = File::create(filler).unwrap();
    let page = [0x5a; PAGE as usize];
    let mut written = 0;
    let error = loop {
        match file.write(&page) {
            Ok(0) => panic!("the filesystem accepted no more bytes without an error"),
            Ok(n) => written += n as u64,
            Err(error) => break error,
        }
    };
    assert_eq!(error.kind(), io::ErrorKind::StorageFull, "{error}");
    let full = written / PAGE * PAGE;
    assert!(full >= free, "the filesystem is too small for this test");
    file.set_len(full - free).unwrap();
}

fn assert_out_of_space(result: Result<(), WriteStateError>) {
    match result {
        Err(WriteStateError::BeforeReplacement(error)) => {
            assert_eq!(error.kind(), io::ErrorKind::StorageFull, "{error}");
        }
        other => panic!("expected ENOSPC before replacement, got {other:?}"),
    }
}

/// Every staging name the writer can leave, in the save's directory and in
/// its recovery directory.
fn staging_files(directory: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(staging_files(&path));
        } else if path.extension().is_some_and(|ext| ext == "partial") {
            found.push(path);
        }
    }
    found
}

#[test]
#[ignore = "needs PINCH64_SMALL_TMPFS, an empty tmpfs of 256 KiB"]
fn a_full_disk_keeps_the_committed_save_and_its_recovery_copy() {
    let root = std::env::var_os("PINCH64_SMALL_TMPFS")
        .map(PathBuf::from)
        .expect("PINCH64_SMALL_TMPFS names an empty tmpfs of 256 KiB");
    check_small_tmpfs(&root);
    let directory = root.join("profile");
    fs::create_dir(&directory).unwrap();
    let path = directory.join("game.sra");
    let filler = root.join("filler");
    let recovery = path.with_added_extension("previous");
    let [first, second, third] = [0x11, 0x22, 0x33].map(|byte| vec![byte; SAVE]);
    let mut history = SaveHistory::default();
    history.write(&path, &first, None).unwrap();
    history.write(&path, &second, Some(&first)).unwrap();
    let first_copy = recovery.join(previous_save_name(&first));
    assert_eq!(fs::read(&first_copy).unwrap(), first);

    let [slot, replaced] = ["slot", "replaced"].map(|name| directory.join(name));
    replace_owned_state(&slot, &replaced, &first, || Ok(true)).unwrap();
    replace_owned_state(&slot, &replaced, &second, || Ok(true)).unwrap();

    // No room to stage the new save: ENOSPC while writing the stage.
    leave_free(&filler, 16 * 1024);
    let card = directory.join("new.mpk");
    assert_out_of_space(create_owned_state(&card, &third));
    assert!(!card.try_exists().unwrap());
    // A save state costs neither the slot's nor the one before it, and these
    // can still change places.
    let states = || [&slot, &replaced].map(|path| fs::read(path).unwrap());
    let refused = replace_owned_state(&slot, &replaced, &third, || Ok(true));
    assert_out_of_space(refused);
    assert_eq!(states(), [&second[..], &first]);
    assert!(swap_owned_states(&slot, &replaced, || Ok(true)).unwrap());
    assert_eq!(states(), [&first[..], &second]);
    assert_eq!(staging_files(&directory), Vec::<PathBuf>::new());
    assert_out_of_space(history.write(&path, &third, Some(&second)));
    assert_eq!(fs::read(&path).unwrap(), second);
    assert_eq!(fs::read(&first_copy).unwrap(), first);
    assert_eq!(staging_files(&directory), Vec::<PathBuf>::new());

    // Room for the stage but not for the outgoing save's recovery copy:
    // ENOSPC after the new bytes were staged, before any replacement.
    leave_free(&filler, 48 * 1024);
    assert_out_of_space(history.write(&path, &third, Some(&second)));
    assert_eq!(fs::read(&path).unwrap(), second);
    assert_eq!(fs::read(&first_copy).unwrap(), first);
    assert!(!recovery.join(previous_save_name(&second)).exists());
    assert_eq!(staging_files(&directory), Vec::<PathBuf>::new());

    // Once space is freed, the same history commits and retains a copy.
    fs::remove_file(&filler).unwrap();
    replace_owned_state(&slot, &replaced, &third, || Ok(true)).unwrap();
    assert_eq!(states(), [&third[..], &first]);
    create_owned_state(&card, &third).unwrap();
    assert_eq!(fs::read(&card).unwrap(), third);
    history.write(&path, &third, Some(&second)).unwrap();
    assert_eq!(fs::read(&path).unwrap(), third);
    assert_eq!(
        fs::read(recovery.join(previous_save_name(&second))).unwrap(),
        second
    );
    assert_eq!(staging_files(&directory), Vec::<PathBuf>::new());
    fs::remove_dir_all(&directory).unwrap();
}
