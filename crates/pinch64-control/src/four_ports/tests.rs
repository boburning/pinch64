// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

#[test]
fn source_identifies_the_commit_and_tracked_changes_only() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let stop = AtomicBool::new(false);
    let git = |args: &[&str]| -> Result<String> {
        let output = isolated_repository("git", root)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()?;
        ensure!(output.status.success(), "git failed: {output:?}");
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    };
    git(&["init", "-q"])?;
    assert!(source_identity(root, &stop).is_none());
    fs::write(root.join("tracked"), "a")?;
    git(&["add", "tracked"])?;
    git(&["commit", "-q", "-m", "Add a synthetic tracked file"])?;
    let head = git(&["rev-parse", "HEAD"])?;
    fs::write(root.join("untracked"), "b")?;
    assert_eq!(
        source_identity(root, &stop),
        Some(json!({"revision":head,"dirty":false}))
    );
    fs::write(root.join("tracked"), "c")?;
    assert_eq!(
        source_identity(root, &stop),
        Some(json!({"revision":head,"dirty":true}))
    );
    Ok(())
}

#[test]
fn reject_an_incomplete_or_damaged_counter_and_unconfirmed_writes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("counter.sav");
    for n in [SRAM_BYTES - 1, SRAM_BYTES + 1] {
        fs::write(&path, vec![0xff; n])?;
        assert!(saved_counter(&path).is_err());
    }
    fs::write(&path, [0; SRAM_BYTES])?;
    assert!(saved_counter(&path).is_err());
    for bad in [
        json!([]),
        json!([{"file":"save","path":path,"error":null,"conflict":"elsewhere"}]),
        json!([{"file":"save","path":path,"error":"write failed","conflict":null}]),
    ] {
        assert!(check_files(&bad, Some(&path)).is_err());
    }
    Ok(())
}
