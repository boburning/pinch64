// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::{
    archive, check,
    inputs::{digest_reader, field},
    json_bytes,
    release::{is_digest, preview, version_numbers},
};
use anyhow::bail;
use flate2::{Compression, GzBuilder};
use pinch64_ci::valid_sha;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    process::{Command, Stdio},
};

fn retrieve(urls: &str, pin: &str, path: &Path) -> Result<()> {
    let temp =
        tempfile::NamedTempFile::new_in(path.parent().context("expected output directory")?)?;
    for url in urls.split_whitespace() {
        if Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--retry",
                "2",
                "--retry-all-errors",
                "--connect-timeout",
                "30",
                "-o",
            ])
            .arg(temp.path())
            .arg(url)
            .status()?
            .success()
        {
            ensure!(
                sha256(temp.path())? == pin,
                "unexpected SHA-256 for {}",
                path.display()
            );
            temp.persist_noclobber(path)?;
            return Ok(());
        }
    }
    bail!("could not download {}", path.display())
}

fn git_archive(repository: &str, commit: &str, out: &Path, paths: &[&str]) -> Result<()> {
    // Construct a deterministic git archive, insulated from the machine's
    // archiver, newline and format settings. No branch or global config writes.
    let checkout = tempfile::tempdir()?;
    let git = || {
        let mut cmd = Command::new("git");
        cmd.current_dir(checkout.path());
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_CONFIG") {
                cmd.env_remove(key);
            }
        }
        cmd.env("GIT_CONFIG_NOSYSTEM", "1").env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        );
        cmd
    };
    check(git().args(["init", "-q"]))?;
    check(git().args(["remote", "add", "origin", repository]))?;
    check(git().args([
        "fetch",
        "-q",
        "--depth",
        "1",
        "--filter=blob:none",
        "origin",
        commit,
    ]))?;
    let prefix = out
        .file_name()
        .and_then(|p| p.to_str())
        .and_then(|s| s.strip_suffix(".tar.gz"))
        .context("expected .tar.gz")?;
    let tar = git()
        .args([
            "-c",
            "tar.umask=0022",
            "archive",
            "--format=tar",
            &format!("--prefix={prefix}/"),
            commit,
        ])
        .args(paths)
        .stderr(Stdio::inherit())
        .output()?;
    ensure!(tar.status.success(), "git archive failed for {commit}");
    let mut gzip = GzBuilder::new()
        .mtime(0)
        .write(fs::File::create_new(out)?, Compression::best());
    gzip.write_all(&tar.stdout)?;
    gzip.finish()?;
    Ok(())
}

pub(super) fn fetch(dir: &Path) -> Result<()> {
    fs::create_dir(dir)?;
    retrieve(ALPINE_URL, ALPINE_SHA, &dir.join(ALPINE))?;
    for lib in &SOURCES {
        retrieve(lib.url, lib.digest, &dir.join(lib.file))?;
    }
    git_archive(
        RUNTIME_REPOSITORY,
        RUNTIME_COMMIT,
        &dir.join(RUNTIME_SOURCE),
        &[],
    )?;
    git_archive(
        APORTS_REPOSITORY,
        APORTS_COMMIT,
        &dir.join(MUSL_PACKAGING),
        &["main/musl"],
    )?;
    fs::write(
        dir.join("type2-runtime.commit"),
        format!("{RUNTIME_COMMIT}\n"),
    )?;
    fs::write(dir.join("aports.commit"), format!("{APORTS_COMMIT}\n"))?;
    for file in [ALPINE].into_iter().chain(PUBLISHED) {
        println!("{}  {file}", sha256(&dir.join(file))?);
    }
    Ok(())
}

pub(super) fn hashes(dir: &Path) -> Result<BTreeMap<String, String>> {
    PUBLISHED
        .iter()
        .map(|&name| {
            let path = dir.join(name);
            regular(&path)?;
            Ok((name.to_owned(), sha256(&path)?))
        })
        .collect()
}

pub(crate) fn pack_receipt(player: &Path, image: &Path, sources: &Path) -> Result<Vec<u8>> {
    let data = json!({"player":sha256(player)?,"image":sha256(image)?,"sources":hashes(sources)?});
    json_bytes(&data)
}

fn metadata(
    tag: &str,
    commit: &str,
    hashes: &BTreeMap<String, String>,
) -> Result<BTreeMap<&'static str, Vec<u8>>> {
    ensure!(valid_sha(commit), "invalid runtime-source commit");
    let version = tag
        .strip_prefix('v')
        .context("invalid runtime-source release tag")?;
    ensure!(
        preview(tag).is_some() || version_numbers(version).is_some(),
        "invalid runtime-source release tag"
    );
    ensure!(
        hashes.len() == PUBLISHED.len()
            && PUBLISHED
                .iter()
                .all(|&k| hashes.get(k).is_some_and(|v| is_digest(v))),
        "expected SHA-256 digests for the six runtime sources"
    );
    let index = json!({
        "release":tag,"pinch64":commit,"runtime":RUNTIME_COMMIT,"aports":APORTS_COMMIT,
        "musl_dev":MUSL_DEV,"alpine":{"name":ALPINE,"url":ALPINE_URL,"sha256":ALPINE_SHA},"sources":hashes
    });
    let readme = format!(
        include_str!("guide.md.in"),
        version = version,
        commit = commit,
        short = &commit[..12],
        folder = format_args!("Pinch64-{version}-AppImage-runtime-source"),
        RUNTIME_REPOSITORY = RUNTIME_REPOSITORY,
        RUNTIME_COMMIT = RUNTIME_COMMIT,
        APORTS_REPOSITORY = APORTS_REPOSITORY,
        APORTS_COMMIT = APORTS_COMMIT,
        MUSL_DEV = MUSL_DEV
    );
    Ok(BTreeMap::from([
        (
            "type2-runtime.commit",
            format!("{RUNTIME_COMMIT}\n").into_bytes(),
        ),
        ("aports.commit", format!("{APORTS_COMMIT}\n").into_bytes()),
        ("SOURCES.json", json_bytes(&index)?),
        ("README.md", readme.into_bytes()),
    ]))
}

pub(crate) fn bundle(dir: &Path, out: &Path, tag: &str, commit: &str) -> Result<()> {
    let digests = hashes(dir)?;
    let mut entries = metadata(tag, commit, &digests)?;
    for name in PUBLISHED {
        let bytes = fs::read(dir.join(name))?;
        ensure!(
            crate::inputs::hex(&digest_reader(bytes.as_slice())?) == digests[name],
            "runtime source changed during assembly: {name}"
        );
        entries.insert(name, bytes);
    }
    let folder = format!("Pinch64-{}-AppImage-runtime-source/", &tag[1..]);
    let tmp = tempfile::tempdir_in(out.parent().context("expected an output directory")?)?;
    let staged = tmp.path().join("runtime.tar.gz");
    archive::write_tar(&staged, 0, 9, |tar| {
        for (file, data) in &entries {
            archive::append_bytes(tar, &format!("{folder}{file}"), 0, 0o644, data)?;
        }
        Ok(())
    })?;
    verify_bundle(&staged, &folder, &entries)?;
    fs::rename(staged, out)?;
    Ok(())
}

fn verify_bundle(path: &Path, folder: &str, expected: &BTreeMap<&str, Vec<u8>>) -> Result<()> {
    let mut seen = BTreeSet::new();
    archive::read_tar(path, |name, header, data| {
        let name = name
            .strip_prefix(folder)
            .context("unexpected runtime-source root")?;
        let original = expected
            .get(name)
            .context("unexpected runtime-source member")?;
        ensure!(
            seen.insert(name.to_owned()),
            "duplicate runtime-source member {name}"
        );
        ensure!(
            header.mode()? == 0o644
                && header.uid()? == 0
                && header.gid()? == 0
                && header.mtime()? == 0,
            "unexpected runtime-source metadata for {name}"
        );
        ensure!(
            header.size()? == original.len() as u64
                && digest_reader(data)? == digest_reader(original.as_slice())?,
            "runtime-source contents differ for {name}"
        );
        Ok(())
    })?;
    ensure!(
        seen.len() == expected.len(),
        "missing runtime-source members"
    );
    Ok(())
}

fn extracted(dir: &Path) -> Result<()> {
    let file = dir.join("SOURCES.json");
    regular(&file)?;
    let index: Value = serde_json::from_slice(&fs::read(file)?)?;
    let actual = hashes(dir)?;
    let expected = metadata(
        field(&index, "release")?,
        field(&index, "pinch64")?,
        &actual,
    )?;
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .context("invalid runtime-source path")?;
        regular(&path)?;
        ensure!(
            PUBLISHED.contains(&name) || expected.contains_key(name) || name == ALPINE,
            "unexpected runtime-source member {name}"
        );
    }
    for (name, bytes) in expected {
        ensure!(
            fs::read(dir.join(name))? == bytes,
            "runtime-source contents differ for {name}"
        );
    }
    // Even a rewritten index cannot replace an upstream pinned library.
    check_sources(dir)
}

pub(super) fn prepare(dir: &Path) -> Result<()> {
    extracted(dir)?;
    let root = dir.join(ALPINE);
    if !root.try_exists()? {
        retrieve(ALPINE_URL, ALPINE_SHA, &root)?;
    }
    ensure!(
        sha256(&root)? == ALPINE_SHA,
        "unexpected SHA-256 for {ALPINE}"
    );
    println!("Verified runtime sources and {ALPINE}. Ready for the runtime command.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const TAG: &str = "v0.1.0-preview.9";
    const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    #[test]
    fn build_script_uses_the_pins() {
        let script = include_str!("../../../../tools/package/appimage/build-runtime.sh");
        for source in &SOURCES {
            if source.name != "musl" {
                assert!(script.contains(&format!(
                    "/in/${}_ARCHIVE",
                    source.name.to_ascii_uppercase()
                )));
            }
        }
        assert!(
            script.contains("/in/$RUNTIME_ARCHIVE") && script.contains("grep -qx \"$MUSL_DEV\"")
        );
        assert_eq!(
            RUNTIME_SOURCE,
            format!("type2-runtime-{}.tar.gz", &RUNTIME_COMMIT[..12])
        );
        assert_eq!(
            MUSL_PACKAGING,
            format!(
                "alpine-musl-{}.tar.gz",
                MUSL_DEV.trim_start_matches("musl-dev-")
            )
        );
        assert!(ALPINE_URL.ends_with(ALPINE));
        assert!(is_digest(ALPINE_SHA));
    }

    #[test]
    fn runtime_source_is_deterministic_and_retains_all_components_and_markers() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut seen = BTreeSet::new();
        for i in 0..2 {
            let dir = tmp.path().join(i.to_string());
            fs::create_dir(&dir)?;
            for name in PUBLISHED {
                fs::write(dir.join(name), name)?;
            }
            let out = dir.join("bundle.tar.gz");
            bundle(&dir, &out, TAG, SHA)?;
            seen.insert(sha256(&out)?);
            let unpacked = dir.join("extracted");
            archive::extract(&out, &unpacked)?;
            let root = unpacked.join("Pinch64-0.1.0-preview.9-AppImage-runtime-source");
            for name in PUBLISHED {
                assert_eq!(fs::read_to_string(root.join(name))?, name);
            }
            assert_eq!(
                fs::read_to_string(root.join("type2-runtime.commit"))?.trim(),
                RUNTIME_COMMIT
            );
            let guide = fs::read_to_string(root.join("README.md"))?;
            for word in [
                SHA,
                "prepare-sources",
                "cargo xtask package appimage runtime",
                "--verify",
                "libfuse",
            ] {
                assert!(guide.contains(word), "{word}");
            }
            assert!(
                extracted(&root)
                    .unwrap_err()
                    .to_string()
                    .contains("SHA-256")
            ); // fixture differs from upstream pin
            fs::write(root.join("unexpected"), "x")?;
            assert!(
                extracted(&root)
                    .unwrap_err()
                    .to_string()
                    .contains("unexpected")
            );
            fs::remove_file(root.join("unexpected"))?;
            fs::write(root.join("README.md"), "x")?;
            assert!(
                extracted(&root)
                    .unwrap_err()
                    .to_string()
                    .contains("README.md")
            );
            fs::remove_file(dir.join(RUNTIME_SOURCE))?;
            assert!(bundle(&dir, &out, TAG, SHA).is_err());
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(dir.join(MUSL_PACKAGING), dir.join(RUNTIME_SOURCE))?;
                assert!(bundle(&dir, &out, TAG, SHA).is_err());
            }
        }
        assert_eq!(seen.len(), 1);
        Ok(())
    }

    #[test]
    fn readback_protects_identity_ownership_and_membership() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let expected = BTreeMap::from([("a", b"first".to_vec()), ("b", b"second".to_vec())]);
        for files in [
            vec!["a"],
            vec!["a", "c"],
            vec!["a", "a", "b"],
            vec!["a", "b"],
            vec!["b", "a"],
        ] {
            let file = tmp.path().join(files.join("-"));
            archive::write_tar(&file, 0, 9, |tar| {
                for &name in &files {
                    let mode = if files[0] == "b" { 0o755 } else { 0o644 };
                    archive::append_bytes(
                        tar,
                        &format!("prefix/{name}"),
                        0,
                        mode,
                        if name == "a" { b"first" } else { b"changed" },
                    )?;
                }
                Ok(())
            })?;
            assert!(verify_bundle(&file, "prefix/", &expected).is_err());
        }
        Ok(())
    }
}
