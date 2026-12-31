// SPDX-License-Identifier: GPL-3.0-or-later

//! Resume is a match on observed inputs, not just a source revision. Bind
//! untracked edits and executable bits. Never export raw environment values.

use super::{Options, Pin};
use crate::process;
use anyhow::{Context, Result, ensure};
use pinch64_artifacts::{digest, digest_reader, hash_hex};
use pinch64_ci::isolated_repository;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    env,
    ffi::OsString,
    fmt::Write,
    fs::{self, File},
    io::ErrorKind,
    path::Path,
};

pub fn file(path: &Path) -> Result<String> {
    digest_reader(File::open(path)?).context("hashing walk input")
}

/// Keep the v2 source fingerprint's ASCII JSON encoding, including non-ASCII
/// paths. Each entry ends in a newline and uses comma-space separators.
fn filename(name: &str) -> Result<String> {
    let mut text = String::new();
    for c in serde_json::to_string(name)?.chars() {
        if c.is_ascii() && c != '\x7f' {
            text.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                write!(text, "\\u{unit:04x}")?;
            }
        }
    }
    Ok(text)
}

fn source_files(root: &Path, names: &str) -> Result<String> {
    let mut hash = Sha256::new();
    for name in names.split_terminator('\0').collect::<BTreeSet<_>>() {
        ensure!(
            !name.is_empty() && !name.contains('\u{fffd}'),
            "ROM source needs UTF-8 paths"
        );
        let path = root.join(name);
        let fields = match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => "null, null".to_owned(),
            info => {
                let info = info?;
                ensure!(info.is_file(), "ROM source needs regular files: {name}");
                #[cfg(unix)]
                let mode = std::os::unix::fs::PermissionsExt::mode(&info.permissions()) & 0o111;
                #[cfg(windows)]
                let mode = match path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    Some("exe" | "bat" | "cmd" | "com") => 0o111,
                    _ => 0,
                };
                format!("\"{}\", {mode}", file(&path)?)
            }
        };
        hash.update(format!("[{}, {fields}]\n", filename(name)?));
    }
    Ok(hash_hex(hash.finalize()))
}

fn git_source(root: &Path, pin: &Pin<'_>) -> Result<(String, Option<String>)> {
    let git = |args: &[&str]| -> Result<String> {
        let result = process::run(
            isolated_repository("git", root)
                .arg("--no-replace-objects")
                .args(args),
            "checking ROM source",
            Some(30),
        )?;
        ensure!(
            result.status.success(),
            "cannot check ROM source: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).context("ROM source needs UTF-8 paths")
    };
    let revision = git(&["rev-parse", "HEAD"])?;
    ensure!(
        revision.trim() == pin.revision,
        "{} is at {}, expected the pinned {}",
        root.display(),
        revision.trim(),
        pin.revision
    );
    let runner = "src/tests/mod.rs";
    let patch = if git(&["hash-object", runner])? != git(&["rev-parse", "HEAD:src/tests/mod.rs"])? {
        // A failed reverse check must never turn a partial hook into a stock run.
        let path = std::path::absolute(pin.patch)?;
        git(&[
            "apply",
            "--reverse",
            "--check",
            path.to_str().context("expected UTF-8 patch path")?,
        ])?;
        Some(file(&path)?)
    } else {
        None
    };
    let names = git(&[
        "ls-files",
        "--cached",
        "--others",
        "--exclude-standard",
        "-z",
    ])?;
    ensure!(!names.is_empty(), "empty ROM source listing");
    Ok((source_files(root, &names)?, patch))
}

fn overrides(vars: impl Iterator<Item = (OsString, OsString)>) -> Value {
    let mut values = json!({});
    for (name, value) in vars {
        let Some(name) = name.to_str() else { continue };
        if matches!(
            name,
            "CARGO_HOME"
                | "CARGO_ENCODED_RUSTFLAGS"
                | "RUSTUP_HOME"
                | "RUSTUP_TOOLCHAIN"
                | "RUSTFLAGS"
                | "RUSTC"
                | "RUSTC_WRAPPER"
                | "RUSTC_WORKSPACE_WRAPPER"
        ) || [
            "CARGO_BUILD_",
            "CARGO_TARGET_",
            "CARGO_PROFILE_",
            "PINCH64_RDP_",
            "PINCH64_NATIVE_",
            "PARALLEL_RDP_",
            "VK_",
            "MESA_",
            "LP_",
            "LD_",
            "DYLD_",
        ]
        .iter()
        .any(|p| name.starts_with(p))
        {
            values[name] = digest(value.as_encoded_bytes()).into();
        }
    }
    values
}

fn host() -> Value {
    #[cfg(unix)]
    {
        let host = rustix::system::uname();
        json!({"os":host.sysname().to_string_lossy(),"arch":host.machine().to_string_lossy(),
            "release":host.release().to_string_lossy()})
    }
    #[cfg(windows)]
    {
        let os = windows_version::OsVersion::current();
        json!({"os":"Windows", "arch":env::consts::ARCH, "release":format!("{}.{}.{}",os.major,os.minor,os.build)})
    }
}

pub fn observe(options: &Options, pin: &Pin<'_>) -> Result<Value> {
    let (source, patch) = git_source(&options.nemu_dir, pin)?;
    Ok(json!({
        "pinch64_sha256":file(&options.pinch64)?,
        "pinch64_source":options.pinch64_source,
        "source_provenance":if options.pinch64_source.is_some() {"caller-supplied"} else {"unavailable"},
        "nemu64_revision":pin.revision,
        "nemu64_source_sha256":source,
        "skip_patch_sha256":patch,
        "walker_sha256":file(pin.walker)?,
        "options":{"fields":options.fields,"render":!options.no_render,"engine":options.engine,"level":options.level},
        "host":host(),
        "environment_sha256":overrides(env::vars_os()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_selected_overrides_and_never_exports_secrets() {
        let entries = [
            ("RUSTFLAGS", "private-path"),
            ("CARGO_REGISTRY_TOKEN", "secret"),
            ("PINCH64_LIBRARY_HOST", "private-service"),
            ("PINCH64_RDP_DEFER", "0"),
            ("PINCH64_NATIVE_RSP", "1"),
        ];
        let values = overrides(
            entries
                .into_iter()
                .map(|(name, value)| (name.into(), value.into())),
        );
        assert_eq!(
            values,
            json!({"RUSTFLAGS":digest(b"private-path"),"PINCH64_RDP_DEFER":digest(b"0"),
            "PINCH64_NATIVE_RSP":digest(b"1")})
        );
    }

    #[test]
    fn source_fingerprints_retain_the_documented_path_encoding() -> Result<()> {
        assert_eq!(
            filename("a\"β😀\x7f\n")?,
            r#""a\"\u03b2\ud83d\ude00\u007f\n""#
        );
        Ok(())
    }
}
