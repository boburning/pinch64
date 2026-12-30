// SPDX-License-Identifier: GPL-3.0-or-later
//! Run the upstream-style build twice inside an imported Alpine root. Give
//! Docker a unique tag for this run, then remove only that tag on exit.

use super::*;
use crate::{check, inputs::hex, json_bytes, output, release::is_digest};
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::BTreeSet, process::Command};

pub(super) const BINARY: &str = "runtime-x86_64";
const SCRIPT: &[u8] = include_bytes!("../../../../tools/package/appimage/build-runtime.sh");

struct Root(String);

impl Drop for Root {
    fn drop(&mut self) {
        // Cleanup must still run when the producer is cancelled.
        if !Command::new("docker")
            .args(["image", "rm", &self.0])
            .status()
            .is_ok_and(|s| s.success())
        {
            eprintln!("Check removal of build image {}", self.0);
        }
    }
}

impl Root {
    fn import(sources: &Path) -> Result<Self> {
        let mut random = [0; 16];
        getrandom::fill(&mut random)
            .map_err(|e| anyhow::anyhow!("generating a local build name: {e}"))?;
        let tag = format!("pinch64-appimage-runtime:build-{}", hex(&random));
        // A lost import response can still leave a tag. Own the cleanup
        // from the moment we submit this run's private random name.
        crate::interrupt::check()?;
        let owned = Root(tag);
        let result = output(
            Command::new("docker")
                .arg("import")
                .arg(sources.join(ALPINE))
                .arg(&owned.0),
        )?;
        ensure!(
            result.trim().strip_prefix("sha256:").is_some_and(is_digest),
            "unexpected docker import output"
        );
        Ok(owned)
    }

    fn build(&self, script: &Path, sources: &Path, out: &Path) -> Result<()> {
        fs::create_dir(out)?;
        let cid = out.with_extension("cid");
        let mut command = Command::new("docker");
        command
            .args([
                "run",
                "--rm",
                "--pull=never",
                "-e",
                &format!("BUILD_JOBS={}", jobs()),
            ])
            .args([
                "-e",
                &format!("MUSL_DEV={MUSL_DEV}"),
                "-e",
                &format!("RUNTIME_ARCHIVE={RUNTIME_SOURCE}"),
                "-e",
                &format!(
                    "RUNTIME_VERSION={RUNTIME_REPOSITORY}/commit/{}",
                    &RUNTIME_COMMIT[..7]
                ),
            ]);
        for source in &SOURCES {
            if source.name != "musl" {
                command.args([
                    "-e",
                    &format!(
                        "{}_ARCHIVE={}",
                        source.name.to_ascii_uppercase(),
                        source.file
                    ),
                ]);
            }
        }
        let ran = check(command.arg("--cidfile").arg(&cid).args([
            "-v",
            &format!("{}:/in:ro", sources.display()),
            "-v",
            &format!("{}:/out", out.display()),
            "-v",
            &format!("{}:/build-runtime.sh:ro", script.display()),
            &self.0,
            "/bin/sh",
            "/build-runtime.sh",
        ]));
        // Killing the client alone need not stop work inside dockerd. The
        // daemon alone supplies this ID outside the container's bind mounts.
        if ran.is_err()
            && let Ok(id) = fs::read_to_string(cid)
            && is_digest(id.trim())
        {
            let _ = Command::new("docker")
                .args(["stop", "--time", "5", id.trim()])
                .status();
        }
        ran?;
        let packages = fs::read_to_string(out.join("packages.txt"))?;
        gcc_version(&packages)?;
        let inputs = link_inputs(&fs::read_to_string(out.join("link.txt"))?)?;
        fs::write(out.join("link-inputs.txt"), inputs)?;
        let path = out.join(BINARY);
        let mut elf = fs::read(&path)?;
        ensure!(
            elf.len() >= 64 && &elf[..6] == b"\x7fELF\x02\x01",
            "invalid stripped runtime"
        );
        elf[8..11].copy_from_slice(b"AI\x02");
        // Root owns the files written by Docker. The host owns the bind mount
        // directory, so it can replace the stripped output with the final ELF.
        fs::remove_file(&path)?;
        fs::write(path, elf)?;
        Ok(())
    }
}

fn link_inputs(log: &str) -> Result<String> {
    let temporary = Regex::new(r"^/tmp/runtime-[[:alnum:]]+\.o$")?;
    let mut inputs = BTreeSet::new();
    for line in log
        .lines()
        .filter(|s| !s.starts_with("clang ") && !s.is_empty())
    {
        if temporary.is_match(line) {
            inputs.insert("runtime.o (runtime.c)".to_owned());
        } else if let Some(file) = line.strip_prefix("/build/") {
            inputs.insert(format!("./{file}"));
        } else {
            inputs.insert(line.to_owned());
        }
    }
    ensure!(!inputs.is_empty(), "empty runtime link record");
    Ok(inputs.into_iter().map(|name| format!("{name}\n")).collect())
}

pub(super) fn gcc_version(packages: &str) -> Result<&str> {
    ensure!(
        packages.lines().any(|s| s == MUSL_DEV),
        "expected {MUSL_DEV} in the build record"
    );
    let mut values = packages
        .split_whitespace()
        .filter_map(|s| s.strip_prefix("gcc-"))
        .filter(|s| s.as_bytes().first().is_some_and(u8::is_ascii_digit));
    let value = values.next().context("missing gcc package")?;
    ensure!(values.next().is_none(), "expected exactly one gcc package");
    Ok(value)
}

pub(super) fn record(dir: &Path, sources: &Path) -> Result<Value> {
    let runtime = dir.join(BINARY);
    regular(&runtime)?;
    Ok(
        json!({"commit":RUNTIME_COMMIT,"alpine":ALPINE,"musl_dev":MUSL_DEV,"aports":APORTS_COMMIT,
        "sha256":sha256(&runtime)?,"sources":sources::hashes(sources)?}),
    )
}

fn compare(first: &Path, second: &Path) -> Result<()> {
    for name in [BINARY, "packages.txt", "link-inputs.txt"] {
        ensure!(
            sha256(&first.join(name))? == sha256(&second.join(name))?,
            "two runtime builds differ in {name}"
        );
    }
    Ok(())
}

pub(super) fn build(dir: &Path, out: &Path) -> Result<()> {
    ensure!(
        cfg!(all(target_os = "linux", target_arch = "x86_64")),
        "build the runtime on Linux x86-64"
    );
    ensure!(!out.try_exists()?, "use a new runtime output directory");
    let sources = dunce::canonicalize(dir)?;
    check_sources(&sources)?;
    let alpine = sources.join(ALPINE);
    regular(&alpine)?;
    ensure!(sha256(&alpine)? == ALPINE_SHA, "unexpected Alpine SHA-256");
    let original = sources::hashes(&sources)?;
    let tmp = tempfile::tempdir()?;
    let work = dunce::canonicalize(tmp.path())?;
    let (a, b) = (work.join("build1"), work.join("build2"));
    let script = work.join("build-runtime.sh");
    fs::write(&script, SCRIPT)?;
    let root = Root::import(&sources)?;
    root.build(&script, &sources, &a)?;
    root.build(&script, &sources, &b)?;
    drop(root);
    compare(&a, &b)?;
    ensure!(
        sources::hashes(&sources)? == original,
        "sources changed during the builds"
    );
    let built = record(&a, &sources)?;
    fs::create_dir(out)?;
    for name in [BINARY, "packages.txt", "link-inputs.txt"] {
        let path = out.join(name);
        fs::copy(a.join(name), &path)?;
        #[cfg(unix)]
        if name == BINARY {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
        }
    }
    fs::write(out.join("runtime.json"), json_bytes(&built)?)?;
    print!("{}", fs::read_to_string(out.join("packages.txt"))?);
    println!(
        "{}  {BINARY} (two builds identical)",
        sha256(&out.join(BINARY))?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_alpine_inputs_and_normalized_link_records_are_required() -> Result<()> {
        let packages = format!("gcc-14.2.0-r4\n{MUSL_DEV}\ngcc-plugins\n");
        assert_eq!(gcc_version(&packages)?, "14.2.0-r4");
        assert!(gcc_version("gcc-14.2.0-r4\n").is_err());
        assert!(gcc_version(&format!("{packages}gcc-13.3\n")).is_err());
        assert_eq!(
            link_inputs("clang -Wl,--trace\n/tmp/runtime-f2F.o\n/build/foo.a\n/build/foo.a\n")?,
            "./foo.a\nruntime.o (runtime.c)\n"
        );
        let script = std::str::from_utf8(SCRIPT)?;
        for var in ["MUSL_DEV", "RUNTIME_ARCHIVE", "RUNTIME_VERSION"] {
            assert!(script.contains(var), "missing {var}");
        }
        let tmp = tempfile::tempdir()?;
        let b = tmp.path().join("b");
        fs::create_dir(&b)?;
        for dir in [tmp.path(), &b] {
            for name in [BINARY, "packages.txt", "link-inputs.txt"] {
                fs::write(dir.join(name), "same")?;
            }
        }
        compare(tmp.path(), &b)?;
        fs::write(b.join("link-inputs.txt"), "different")?;
        assert!(compare(tmp.path(), &b).is_err());
        Ok(())
    }
}

#[cfg(target_os = "linux")]
#[test]
fn interrupted_build_stops_only_the_owned_container_and_removes_the_tag() -> Result<()> {
    use std::{env, os::unix::fs::PermissionsExt};

    const FIXTURE: &str = "PINCH64_RUNTIME_INTERRUPT_TEST";
    if let Some(test_dir) = env::var_os(FIXTURE) {
        ensure!(
            env::var_os("PATH").as_ref() == Some(&test_dir),
            "expected a private fake Docker client"
        );
        crate::interrupt::listen()?;
        let temp = tempfile::tempdir_in(&test_dir)?;
        let dir = temp.path();
        let result = Root::import(dir);
        if env::var("DURING")? == "import" {
            assert!(result.is_err());
        } else {
            let root = result?;
            assert!(
                root.build(&dir.join("script"), dir, &dir.join("build1"))
                    .is_err()
            );
        }
        assert!(crate::interrupt::pending());
        return Ok(());
    }
    // Isolate signal handling from other tests. No Docker installation,
    // registry, privileged action or host container is involved.
    for during in ["import", "run"] {
        let dir = tempfile::tempdir()?;
        let fake = dir.path().join("docker");
        fs::write(
            &fake,
            r#"#!/bin/sh
set -eu
id=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
case "$1" in
  import)
    echo "$3" > tag
    if test "$DURING" = import; then
      kill -TERM "$PPID"
      /bin/sleep 5
      echo delayed > stalled
    fi
    echo "sha256:$id" ;;
  run)
    while [ "$1" != "--cidfile" ]; do shift; done
    echo "$id" > "$2"
    kill -INT "$PPID"
    exec /bin/sleep 10 ;;
  stop) echo "$4" > stopped ;;
  image) test "$2" = rm; echo "$3" > removed ;;
  *) exit 1 ;;
esac
"#,
        )?;
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700))?;
        let status = Command::new(env::current_exe()?)
        .args(["--exact","appimage::runtime::interrupted_build_stops_only_the_owned_container_and_removes_the_tag"])
        .env_clear().env("PATH",dir.path()).env(FIXTURE,dir.path()).env("DURING",during)
        .current_dir(dir.path()).output()?;
        ensure!(status.status.success(), "{status:?}");
        let tag = fs::read_to_string(dir.path().join("tag"))?;
        assert!(tag.starts_with("pinch64-appimage-runtime:build-"));
        assert_eq!(tag, fs::read_to_string(dir.path().join("removed"))?);
        if during == "run" {
            assert_eq!(
                fs::read_to_string(dir.path().join("stopped"))?.trim(),
                "a".repeat(64)
            );
        }
        assert_eq!(
            fs::read_dir(dir.path())?.count(),
            if during == "run" { 4 } else { 3 }
        );
    }
    Ok(())
}
