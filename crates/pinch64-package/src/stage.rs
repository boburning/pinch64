// SPDX-License-Identifier: GPL-3.0-or-later
//! Staging is write-once. Package metadata describes the files before adding
//! the manifest itself. Verify a full extraction before publishing the output.

use crate::{
    archive,
    inputs::{check_name, regular_files, sha256},
    json_bytes,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

pub(crate) struct Stage {
    pub path: PathBuf,
}

impl Stage {
    pub(crate) fn new(path: PathBuf) -> Result<Self> {
        fs::create_dir(&path)?;
        Ok(Self { path })
    }

    pub(crate) fn put(&self, name: &str, data: impl AsRef<[u8]>) -> Result<()> {
        let bytes = data.as_ref();
        ensure!(!bytes.is_empty(), "empty package file {name}");
        check_name(name)?;
        let path = self.path.join(name);
        fs::create_dir_all(path.parent().context("missing package directory")?)?;
        File::create_new(&path)
            .with_context(|| format!("adding {name}"))?
            .write_all(bytes)?;
        Ok(())
    }

    pub(crate) fn copy(&self, from: &Path, name: &str) -> Result<()> {
        self.put(
            name,
            fs::read(from).with_context(|| format!("reading {}", from.display()))?,
        )
    }

    pub(crate) fn executable(&self, name: &str) -> Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(self.path.join(name), fs::Permissions::from_mode(0o755))?;
        }
        #[cfg(not(unix))]
        let _ = name;
        Ok(())
    }

    pub(crate) fn inventory(&self) -> Result<Value> {
        inventory(&self.path)
    }

    pub(crate) fn manifest(&self, data: &Value) -> Result<()> {
        self.put("MANIFEST.json", json_bytes(data)?)
    }

    pub(crate) fn pack(&self, out: &Path, epoch: u32) -> Result<()> {
        self.pack_with(out, epoch, |archive, dest| {
            archive::extract(archive, dest).map(drop)
        })
    }

    /// An independent consumer must be able to unpack the generated player.
    /// Use CMake's libarchive only on the private archive we just wrote here.
    /// Caller-supplied files still go through our restricted reader.
    pub(crate) fn pack_player(&self, out: &Path, epoch: u32) -> Result<()> {
        self.pack_with(out, epoch, |archive, dest| {
            fs::create_dir(dest)?;
            crate::check(
                std::process::Command::new("cmake")
                    .current_dir(dest)
                    .args(["-E", "tar", "xf"])
                    .arg(dunce::canonicalize(archive)?),
            )
        })
    }

    fn pack_with(
        &self,
        out: &Path,
        epoch: u32,
        read: impl FnOnce(&Path, &Path) -> Result<()>,
    ) -> Result<()> {
        let expected = self.inventory()?;
        if out.extension().is_some_and(|e| e == "zip") {
            archive::write_zip(&self.path, out, epoch)?;
        } else {
            archive::write_tar(out, epoch, 5, |tar| {
                for (name, path) in regular_files(&self.path)? {
                    let mode = if expected[&name]["executable"] == true {
                        0o755
                    } else {
                        0o644
                    };
                    let file = File::open(path)?;
                    archive::append(tar, &name, epoch, mode, file.metadata()?.len(), file)?;
                }
                Ok(())
            })?;
        }
        let verify =
            tempfile::tempdir_in(self.path.parent().context("missing staging directory")?)?;
        let unpacked = verify.path().join("contents");
        read(out, &unpacked)?;
        let actual = inventory(&unpacked)?;
        if expected != actual {
            differences(&expected, &actual, "archive");
            anyhow::bail!("archive extraction differs from staged files");
        }
        Ok(())
    }
}

pub(crate) fn inventory(dir: &Path) -> Result<Value> {
    let mut files = BTreeMap::new();
    for (name, path) in regular_files(dir)? {
        let entry = file_info(&path)?;
        files.insert(name, entry);
    }
    Ok(serde_json::to_value(files)?)
}

pub(crate) fn file_info(path: &Path) -> Result<Value> {
    let attrs = path.metadata()?;
    let mut entry = json!({"size":attrs.len(),"sha256":sha256(path)?});
    if cfg!(unix) {
        entry["executable"] = Value::Bool(executable(path)?);
    }
    Ok(entry)
}

fn executable(path: &Path) -> Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(path.metadata()?.permissions().mode() & 0o100 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(false)
    }
}

const MAX_FIELDS: usize = 20;

// JSON Pointer names only. Build metadata values can contain the builder's
// local paths. Bound the report even for a completely changed dependency tree.
fn differing_paths(
    first: Option<&Value>,
    second: Option<&Value>,
    path: &str,
    out: &mut Vec<String>,
) {
    if first == second || out.len() > MAX_FIELDS {
        return;
    }
    match (first, second) {
        (Some(Value::Object(left)), Some(Value::Object(right))) => {
            for key in left
                .keys()
                .chain(right.keys().filter(|k| !left.contains_key(*k)))
            {
                let escaped = key.replace('~', "~0").replace('/', "~1");
                differing_paths(
                    left.get(key),
                    right.get(key),
                    &format!("{path}/{escaped}"),
                    out,
                );
                if out.len() > MAX_FIELDS {
                    break;
                }
            }
        }
        (Some(Value::Array(left)), Some(Value::Array(right))) => {
            for i in 0..left.len().max(right.len()) {
                differing_paths(left.get(i), right.get(i), &format!("{path}/{i}"), out);
                if out.len() > MAX_FIELDS {
                    break;
                }
            }
        }
        _ => out.push(path.into()),
    }
}

fn differences(first: &Value, second: &Value, name: &str) {
    let mut paths = Vec::new();
    differing_paths(Some(first), Some(second), "", &mut paths);
    if paths.is_empty() {
        eprintln!("{name}: parsed values match but bytes or file metadata differ");
    }
    for path in paths.iter().take(MAX_FIELDS) {
        eprintln!("{name}: differing field {path:?}");
    }
    if paths.len() > MAX_FIELDS {
        eprintln!("{name}: additional differing fields omitted");
    }
}

pub(crate) fn compare(a: &Path, b: &Path) -> Result<()> {
    let left = sha256(a)?;
    let right = sha256(b)?;
    if left == right {
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    archive::extract(a, &first)?;
    archive::extract(b, &second)?;
    let left_files = inventory(&first)?;
    let right_files = inventory(&second)?;
    differences(&left_files, &right_files, "archive");
    for name in ["MANIFEST.json", "SYMBOLS.json", "SBOM.cdx.json"] {
        if left_files[name] == right_files[name] {
            continue;
        }
        let read =
            |dir: &Path| serde_json::from_slice::<Value>(&fs::read(dir.join(name)).ok()?).ok();
        if let (Some(old), Some(new)) = (read(&first), read(&second)) {
            differences(&old, &new, name);
        } else {
            eprintln!("{name}: could not compare structured metadata");
        }
    }
    anyhow::bail!(
        "rebuild differs for {} (sha256 {left} and {right})",
        a.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn differing_field_names_are_bounded_escaped_and_value_free() {
        let mut fields = Vec::new();
        let a = json!({"a/b~":null,"values":[{"key":"private-value"}]});
        let b = json!({"values":[{"key":"other"}]});
        differing_paths(Some(&a), Some(&b), "", &mut fields);
        assert_eq!(fields, ["/a~1b~0", "/values/0/key"]);
        fields.clear();
        differing_paths(
            Some(&json!(vec![1; 30])),
            Some(&json!(vec![2; 30])),
            "",
            &mut fields,
        );
        assert_eq!(fields.len(), MAX_FIELDS + 1);
    }

    #[test]
    fn never_replace_a_staged_file_or_ignore_extra_entries() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let stage = Stage::new(tmp.path().join("stage"))?;
        stage.put("bin/tool", "hello")?;
        assert!(stage.put("bin/tool", "later").is_err());
        assert!(stage.put("../tool", "outside").is_err());
        assert!(stage.put("empty", "").is_err());
        stage.executable("bin/tool")?;
        if cfg!(unix) {
            assert_eq!(stage.inventory()?["bin/tool"]["executable"], true);
        }
        let a = tmp.path().join("a.tar.gz");
        let b = tmp.path().join("b.tar.gz");
        stage.pack(&a, 1_700_000_000)?;
        stage.put("extra", "changed")?;
        stage.pack(&b, 1_700_000_000)?;
        assert!(compare(&a, &b).is_err());
        Ok(())
    }
}
