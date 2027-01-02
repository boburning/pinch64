// SPDX-License-Identifier: GPL-3.0-or-later
//! The candidate, driver kit and core use the same linked-edge selection,
//! checked local source classifications and license files. The player adds
//! choices for Slint, compiled resources and host-specific dependencies.

use crate::{
    build::Build,
    inputs::{field, patch, sha256, source_tree_sha256},
    json_bytes, output,
    source::Revision,
    stage::Stage,
};
use anyhow::{Context, Result, ensure};
use pinch64_ci::WEB;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};
use time::OffsetDateTime;
use uuid::Uuid;

pub(crate) mod player;
mod renderer;

pub(crate) const TABLE: &str =
    "| Component | Version | License | Texts |\n| --- | --- | --- | --- |\n";

pub(crate) struct Linked {
    pub name: String,
    pub version: String,
    pub license: String,
    pub directory: PathBuf,
    pub local: bool,
    pub extra: Vec<PathBuf>,
}

pub(crate) fn package<'a>(packages: &'a [Value], name: &str) -> Result<(&'a str, &'a Path)> {
    let mut entries = packages.iter().filter(|v| v["name"] == name);
    let item = entries.next().with_context(|| format!("missing {name}"))?;
    ensure!(
        entries.next().is_none(),
        "expected exactly one version of {name}"
    );
    Ok((
        field(item, "version")?,
        Path::new(field(item, "manifest_path")?)
            .parent()
            .context("missing crate directory")?,
    ))
}

pub(crate) fn linked(
    build: &Build<'_>,
    packages: &[Value],
    args: &[&str],
    dev: bool,
) -> Result<Vec<Linked>> {
    let edges = if dev {
        "normal,dev,no-proc-macro"
    } else {
        "normal,no-proc-macro"
    };
    let tree = output(
        build
            .command("cargo")
            .args(["tree", "--offline", "--locked"])
            .args(args)
            .args([
                "-e",
                edges,
                "--target",
                build.platform.target(),
                "--prefix",
                "none",
                "-f",
                "{p}|{l}",
            ]),
    )?;
    parse_tree(&tree, packages)
}

fn parse_tree(tree: &str, packages: &[Value]) -> Result<Vec<Linked>> {
    let mut metadata = BTreeMap::new();
    for item in packages {
        let key = (field(item, "name")?, field(item, "version")?);
        ensure!(
            metadata.insert(key, item).is_none(),
            "multiple sources for {key:?}"
        );
    }
    let mut found = BTreeMap::new();
    for line in tree.lines() {
        let Some((label, license)) = line.split_once('|') else {
            continue;
        };
        let mut fields = label.split_whitespace();
        let name = fields.next().context("missing Cargo name")?;
        let version = fields
            .next()
            .and_then(|s| s.strip_prefix('v'))
            .context("missing crate version")?;
        let data = metadata
            .get(&(name, version))
            .with_context(|| format!("missing Cargo metadata for {name} {version}"))?;
        let directory = Path::new(field(data, "manifest_path")?)
            .parent()
            .context("invalid Cargo path")?
            .to_owned();
        let license = license.strip_suffix(" (*)").unwrap_or(license).trim();
        found.insert(
            (name, version),
            Linked {
                name: name.into(),
                version: version.into(),
                license: license.into(),
                directory,
                local: data["source"].is_null(),
                extra: Vec::new(),
            },
        );
    }
    ensure!(!found.is_empty(), "empty linked crate graph");
    Ok(found.into_values().collect())
}

fn license_texts(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if [
            "license",
            "licence",
            "copying",
            "notice",
            "unlicense",
            "copyright",
        ]
        .iter()
        .any(|p| name.starts_with(p))
            && entry.file_type()?.is_file()
        {
            files.push(entry.path());
        }
    }
    files.sort();
    Ok(files)
}

fn crate_texts(item: &Linked, linked: &[Linked]) -> Result<Vec<PathBuf>> {
    let mut texts = license_texts(&item.directory)?;
    texts.extend(item.extra.clone());
    if texts.is_empty()
        && matches!(
            item.name.as_str(),
            "cranelift-assembler-x64"
                | "cranelift-bitset"
                | "wasmtime-internal-core"
                | "wasmtime-internal-jit-icache-coherence"
        )
        && let Some(owner) = linked
            .iter()
            .find(|other| other.name == "cranelift-codegen")
    {
        texts = license_texts(&owner.directory)?;
    }
    Ok(texts)
}

/// Parse Cargo.lock solely for the recorded registry digests. Cargo metadata
/// supplied the selected packages, versions and paths already.
#[derive(Deserialize)]
struct Lock {
    package: Vec<Locked>,
}
#[derive(Deserialize)]
struct Locked {
    name: String,
    version: String,
    checksum: Option<String>,
}

pub(crate) type Checksums = BTreeMap<(String, String), String>;

fn lock_checksums(source: &Path) -> Result<Checksums> {
    let lock: Lock = toml::from_str(&fs::read_to_string(source.join("Cargo.lock"))?)?;
    Ok(lock
        .package
        .into_iter()
        .filter_map(|p| p.checksum.map(|hash| ((p.name, p.version), hash)))
        .collect())
}

pub(crate) fn component(
    checksums: &Checksums,
    name: &str,
    version: &str,
    license: &str,
) -> Result<Value> {
    let checksum = checksums
        .get(&(name.to_owned(), version.to_owned()))
        .with_context(|| format!("missing Cargo.lock checksum for {name} {version}"))?;
    let purl = format!("pkg:cargo/{name}@{}", version.replace('+', "%2B"));
    Ok(
        json!({"type":"library","bom-ref":purl,"name":name,"version":version,"purl":purl,
        "licenses":[{"expression":license}],"hashes":[{"alg":"SHA-256","content":checksum}]}),
    )
}

pub(crate) struct Notices {
    pub rustc: String,
    pub rows: String,
    pub checksums: Checksums,
    pub components: Vec<Value>,
}

pub(crate) fn collect(build: &Build<'_>, stage: &Stage, linked: &[Linked]) -> Result<Notices> {
    let checksums = lock_checksums(&build.source)?;
    let mut rows = TABLE.to_owned();
    let mut components = Vec::new();
    let mut missing = Vec::new();
    for item in linked {
        let Linked {
            name,
            version,
            license,
            ..
        } = item;
        let local_patch = patch(name, version);
        if item.local && local_patch.is_none() {
            continue;
        }
        ensure!(
            !license.trim().is_empty(),
            "missing license expression for {name} {version}"
        );
        let texts = crate_texts(item, linked)?;
        let mut names = Vec::new();
        for path in texts {
            let file = path
                .file_name()
                .and_then(|p| p.to_str())
                .context("invalid license path")?;
            let dest = format!("licenses/{name}-{version}/{file}");
            stage.copy(&path, &dest)?;
            names.push(format!("\x60{dest}\x60"));
        }
        if names.is_empty() {
            missing.push(format!("{name} {version}"));
        }
        let mut listed = names.join(", ");
        let expression = license
            .split('/')
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(" OR ");
        let value = if let Some(patch) = local_patch {
            ensure!(item.local, "patch {name} has an unexpected registry source");
            write!(
                listed,
                ". See \x60{patch}/PINCH64.md\x60 in the source archive for the Pinch64 patch."
            )?;
            json!({"type":"library","bom-ref":format!("patched:{name}@{version}"),"name":name,"version":version,
                "description":format!("Pinch64 local patch with SHA-256 of the patched tree in {patch}."),
                "hashes":[{"alg":"SHA-256","content":source_tree_sha256(&item.directory)?}],
                "licenses":[{"expression":expression}],
                "externalReferences":[{"type":"vcs","url":format!("{WEB}/tree/{}/{patch}",build.revision.commit)}]})
        } else {
            component(&checksums, name, version, &expression)?
        };
        components.push(value);
        writeln!(
            rows,
            "| {name} (Rust crate) | {version} | {license} | {listed} |"
        )?;
    }
    components.extend(renderer::collect(build, stage, &mut rows)?);
    let rustc = build.version("rustc")?;
    let sysroot = output(build.command("rustc").args(["--print", "sysroot"]))?;
    let docs = Path::new(sysroot.trim()).join("share/doc/rust");
    stage.copy(
        &docs.join("COPYRIGHT-library.html"),
        "licenses/rust-std/COPYRIGHT-library.html",
    )?;
    for file in fs::read_dir(docs.join("licenses"))? {
        let file = file?;
        if file.path().extension().is_some_and(|s| s == "txt") {
            stage.copy(
                &file.path(),
                &format!("licenses/rust-std/{}", file.file_name().to_string_lossy()),
            )?;
        }
    }
    writeln!(
        rows,
        "| Rust standard library | {rustc} | MIT OR Apache-2.0, see COPYRIGHT-library.html | \x60licenses/rust-std/\x60 |"
    )?;
    ensure!(
        missing.is_empty(),
        "missing license texts for {}",
        missing.join(", ")
    );
    Ok(Notices {
        rustc,
        rows,
        checksums,
        components,
    })
}

fn stage_copying(source: &Path, commit: &str, stage: &Stage, license_file: &str) -> Result<()> {
    stage.copy(&source.join("LICENSE"), license_file)?;
    // The core ships COPYING. Leave other paths such as LICENSE.txt alone.
    let mut copying = fs::read_to_string(source.join("COPYING.md"))?
        .replace("](LICENSE)", &format!("]({license_file})"))
        .replace("`LICENSE`", &format!("`{license_file}`"));
    for folder in ["docs", "site"] {
        copying = copying.replace(
            &format!("]({folder}/"),
            &format!("]({WEB}/blob/{commit}/{folder}/"),
        );
    }
    stage.put("COPYING.md", copying)
}

pub(crate) fn workspace(build: &Build<'_>, stage: &Stage, license_file: &str) -> Result<()> {
    stage_copying(&build.source, &build.revision.commit, stage, license_file)?;
    // The directly incorporated code retains its own permission notices.
    for (package, file) in [
        ("pinch64-core", "ipl2_checksum"),
        ("pinch64-core", "rsp_divider"),
        ("pinch64-core", "save_boards"),
        ("pinch64-host", "rumble_games"),
    ] {
        let data =
            fs::read_to_string(build.source.join(format!("crates/{package}/src/{file}.rs")))?;
        let lines = data
            .lines()
            .take_while(|s| s.is_empty() || (s.starts_with("//") && !s.starts_with("//!")))
            .map(|s| s.trim_start_matches("//").trim_start())
            .collect::<Vec<_>>()
            .join("\n");
        ensure!(
            lines.contains("Copyright") && lines.contains("Permission"),
            "review the third-party notice in {file}.rs"
        );
        stage.put(
            &format!("licenses/{package}/{file}.txt"),
            format!("{}\n", lines.trim()),
        )?;
    }
    Ok(())
}

pub(crate) struct Subject<'a> {
    pub name: &'a str,
    pub file: &'a str,
    pub kind: &'a str,
    pub license: &'a str,
}

impl Notices {
    pub(crate) fn write_sbom(
        &self,
        stage: &Stage,
        revision: &Revision,
        subject: Subject<'_>,
    ) -> Result<()> {
        let hash = sha256(&stage.path.join(subject.file))?;
        let bom = self.sbom(revision, &subject, &hash)?;
        stage.put("SBOM.cdx.json", json_bytes(&bom)?)
    }

    fn sbom(&self, revision: &Revision, subject: &Subject<'_>, hash: &str) -> Result<Value> {
        let commit = &revision.commit;
        let mut components = self.components.clone();
        let version = self
            .rustc
            .strip_prefix("rustc ")
            .and_then(|s| s.split_whitespace().next())
            .unwrap_or(&self.rustc);
        components.push(json!({"type":"library","bom-ref":"rust-std","name":"Rust standard library","version":version,
            "description":self.rustc,"licenses":[{"license":{"name":"See licenses/rust-std/COPYRIGHT-library.html"}}]}));
        let mut depends = Vec::new();
        let mut seen = BTreeSet::new();
        for item in &components {
            let reference = field(item, "bom-ref")?;
            ensure!(
                seen.insert(reference),
                "duplicate SBOM reference {reference}"
            );
            if item["type"] != "file" {
                depends.push(reference);
            }
        }
        let timestamp = OffsetDateTime::from_unix_timestamp(revision.epoch.into())?
            .format(&time::format_description::well_known::Rfc3339)?;
        let component = json!({"type":subject.kind,"bom-ref":subject.file,"name":subject.name,"version":commit,
            "licenses":[{"expression":subject.license}],"hashes":[{"alg":"SHA-256","content":hash}],
            "externalReferences":[{"type":"vcs","url":format!("{WEB}/tree/{commit}")}]});
        let mut bom = json!({"bomFormat":"CycloneDX","specVersion":"1.5","version":1,
            "metadata":{"timestamp":timestamp,"component":component},"components":components,
            "dependencies":[{"ref":subject.file,"dependsOn":depends}]});
        bom["serialNumber"] = serial(&bom)?;
        Ok(bom)
    }
}

/// A deterministic content-derived UUID. Version 8 permits SHA-256 input.
pub(crate) fn serial(bom: &Value) -> Result<Value> {
    let digest = Sha256::digest(json_bytes(bom)?);
    let uuid = Uuid::new_v8(digest[..16].try_into().unwrap());
    Ok(json!(format!("urn:uuid:{uuid}")))
}

#[test]
fn copying_points_to_the_bundled_license_in_each_package() -> Result<()> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let tmp = tempfile::tempdir()?;
    for name in ["COPYING", "LICENSE"] {
        let stage = Stage::new(tmp.path().join(name))?;
        stage_copying(&source, "revision", &stage, name)?;
        let notice = fs::read_to_string(stage.path.join("COPYING.md"))?;
        assert!(notice.contains(&format!("]({name})")));
        assert!(notice.contains(&format!("`{name}`")));
        assert_eq!(
            fs::read(stage.path.join(name))?,
            fs::read(source.join("LICENSE"))?
        );
    }
    Ok(())
}
