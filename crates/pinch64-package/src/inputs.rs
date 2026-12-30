// SPDX-License-Identifier: GPL-3.0-or-later
//! The advisory gate and distributors must agree on the identity of local sources.

use crate::output;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{path::Path, process::Command};

#[path = "fingerprint.rs"]
mod fingerprint;
#[cfg(target_os = "linux")]
pub(crate) use fingerprint::relative_name;
pub(crate) use fingerprint::{check_name, digest_reader, hash_entry, regular_files};
pub use fingerprint::{hex, sha256, source_tree_sha256};

/// (crate, unmodified Cargo version, location in the corresponding source).
pub const PATCHED_SOURCES: &[(&str, &str, &str)] = &[
    (
        "accesskit_unix",
        "0.24.2",
        "third_party/accesskit_unix-0.24.2",
    ),
    ("rfd", "0.18.0", "third_party/rfd-0.18.0"),
];

pub(crate) fn patch(name: &str, version: &str) -> Option<&'static str> {
    PATCHED_SOURCES
        .iter()
        .find_map(|&(n, v, path)| ((name, version) == (n, v)).then_some(path))
}

pub(crate) fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .with_context(|| format!("missing or invalid {key}"))
}

pub fn metadata(root: &Path, args: &[&str]) -> Result<Vec<Value>> {
    cargo_metadata(root, &mut Command::new("cargo"), args)
}

pub(crate) fn cargo_metadata(
    root: &Path,
    cargo: &mut Command,
    args: &[&str],
) -> Result<Vec<Value>> {
    let json = output(
        cargo
            .current_dir(root)
            .args(["metadata", "--locked", "--format-version", "1"])
            .args(args),
    )?;
    #[derive(serde::Deserialize)]
    struct Graph {
        workspace_members: Vec<Value>,
        packages: Vec<Value>,
    }
    let graph: Graph = serde_json::from_str(&json)?;
    check_local(
        &root.canonicalize()?,
        &graph.workspace_members,
        &graph.packages,
    )?;
    Ok(graph.packages)
}

// Path dependencies, local patches and workspace packages all have null source.
// Classify before allowing tools to omit first-party code from the notices.
fn check_local(root: &Path, members: &[Value], packages: &[Value]) -> Result<()> {
    for pkg in packages {
        if !pkg.get("source").context("missing Cargo source")?.is_null() {
            continue;
        }
        let name = field(pkg, "name")?;
        let manifest = Path::new(field(pkg, "manifest_path")?).canonicalize()?;
        let expected = if let Some(path) = patch(name, field(pkg, "version")?) {
            let license = match name {
                "accesskit_unix" => "MIT OR Apache-2.0",
                _ => "MIT",
            };
            ensure!(pkg["license"] == license, "review the {name} patch license");
            root.join(path)
        } else {
            match name {
                "pinch64-hybrid" => root.join("research/pinch64-hybrid"),
                "pinch64-hybrid-machine" => root.join("research/pinch64-hybrid/machine"),
                _ => {
                    ensure!(
                        name.starts_with("pinch64-") && members.contains(&pkg["id"]),
                        "unreviewed local crate {name}"
                    );
                    root.join("crates").join(name)
                }
            }
        };
        ensure!(
            manifest == expected.join("Cargo.toml"),
            "unexpected source for {name}"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn only_reviewed_local_paths_survive_a_source_move() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        for folder in ["checkout", "archive/src"] {
            let root = tmp.path().join(folder);
            fs::create_dir_all(&root)?;
            let root = root.canonicalize()?;
            let local = |name: &str, path: &str, id: &str| {
                let manifest = root.join(path).join("Cargo.toml");
                fs::create_dir_all(manifest.parent().unwrap()).unwrap();
                fs::write(&manifest, "").unwrap();
                json!({"id": id, "name": name, "version":"0.1.0", "source":null, "manifest_path":manifest})
            };
            let core = local("pinch64-core", "crates/pinch64-core", "core");
            let hybrid = local("pinch64-hybrid", "research/pinch64-hybrid", "research");
            let machine = local(
                "pinch64-hybrid-machine",
                "research/pinch64-hybrid/machine",
                "machine",
            );
            let mut rfd = local("rfd", "third_party/rfd-0.18.0", "rfd");
            rfd["license"] = json!("MIT");
            rfd["version"] = json!("0.18.0");
            let mut accesskit = local(
                "accesskit_unix",
                "third_party/accesskit_unix-0.24.2",
                "accesskit",
            );
            accesskit["license"] = json!("MIT OR Apache-2.0");
            accesskit["version"] = json!("0.24.2");
            let members = [json!("core")];
            check_local(
                &root,
                &members,
                &[
                    core.clone(),
                    hybrid,
                    machine,
                    accesskit.clone(),
                    rfd.clone(),
                ],
            )?;
            for patch in [&accesskit, &rfd] {
                for (field, value) in [("license", "Apache-2.0"), ("version", "9.9.9")] {
                    let mut bad = patch.clone();
                    bad[field] = json!(value);
                    assert!(check_local(&root, &members, &[bad]).is_err());
                }
            }
            let mut moved = rfd;
            moved["manifest_path"] = core["manifest_path"].clone();
            for bad in [
                moved,
                local("unknown", "third_party/unknown", "external"),
                local("pinch64-core", "crates/pinch64-core", "external"),
                local("pinch64-core", "vendor/pinch64-core", "core"),
            ] {
                assert!(check_local(&root, &members, &[bad]).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn patch_receipt_uses_ordered_relative_names_and_contents() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        for folder in ["checkout", "archive/src"] {
            let root = tmp.path().join(folder);
            fs::create_dir_all(root.join("src"))?;
            fs::write(root.join("src/lib.rs"), b"patched")?;
            fs::write(root.join("LICENSE"), b"notice")?;
            let expected = "416eb987fc8f59da6866310308eb4b0903b5df4e2c51bf44960899fd2f466f49";
            assert_eq!(source_tree_sha256(&root)?, expected);
            fs::write(root.join("src/lib.rs"), b"upstream")?;
            assert_ne!(source_tree_sha256(&root)?, expected);
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(root.join("src"), root.join("other"))?;
                assert!(source_tree_sha256(&root).is_err());
            }
        }
        Ok(())
    }
}
