// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use std::os::unix::process::ExitStatusExt;
use std::process::Command;

#[test]
fn interrupted_commit_retains_progress_and_allows_retry() {
    const CHILD: &str = "PINCH64_TEST_INTERRUPTED_COMMIT";
    let old: Vec<_> = (0..32768).map(|i| (i ^ (i >> 8)) as u8).collect();
    let new: Vec<_> = old.iter().map(|b| !b).collect();
    let hardware = LaunchHardware::default();
    let open = |root: &Path| {
        boot(
            &root.join("game.z64"),
            &root.join("profile"),
            hardware,
            NO_PAKS,
        )
        .unwrap()
    };
    if std::env::var_os(CHILD).is_some() {
        let (mut session, mut progress) = open(Path::new("."));
        assert_eq!(session.save(), Some(old.as_slice()));
        session.reset_with_save(new.into_boxed_slice()).unwrap();
        let result = progress.sync(&session);
        panic!("expected SIGXFSZ during sync, got {result:?}");
    }

    let scratch = scratch("interrupted");
    let game = scratch.0.join("game.z64");
    fs::write(&game, cartridge_bytes(0x30)).unwrap();
    let (mut session, mut progress) = open(&scratch.0);
    session
        .reset_with_save(old.clone().into_boxed_slice())
        .unwrap();
    progress.sync(&session).unwrap();
    let save = progress.cartridge.as_ref().unwrap().path.clone();
    drop(progress);

    // Only the child has a file limit. Linux short-writes the stage, then
    // delivers SIGXFSZ when write_all attempts to write the remaining bytes.
    let child = Command::new("/bin/sh")
        .args(["-c", r#"ulimit -c 0 && ulimit -f 2 && exec "$@""#, "sh"])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap()])
        .current_dir(&scratch.0)
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert_eq!(child.status.signal(), Some(25), "{child:?}");
    let stage = save.with_added_extension("partial");
    let partial = fs::read(&stage).unwrap();
    assert!(!partial.is_empty() && partial.len() < new.len());
    assert!(new.starts_with(&partial));
    assert_eq!(fs::read(&save).unwrap(), old);

    let (mut session, mut progress) = open(&scratch.0);
    assert_eq!(session.save(), Some(old.as_slice()));
    session
        .reset_with_save(new.clone().into_boxed_slice())
        .unwrap();
    progress.sync(&session).unwrap();
    drop(progress);
    assert_eq!(fs::read(stage).unwrap(), partial);
    let previous = save
        .with_added_extension("previous")
        .join(format!("pinch64-{}.raw", pinch64_host::sha256_hex(&old)));
    assert_eq!(fs::read(previous).unwrap(), old);
    assert_eq!(fs::read(save).unwrap(), new);
    assert_eq!(open(&scratch.0).0.save(), Some(new.as_slice()));
    assert_eq!(fs::read(game).unwrap(), cartridge_bytes(0x30));
}
