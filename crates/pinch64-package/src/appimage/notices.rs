// SPDX-License-Identifier: GPL-3.0-or-later
//! The ELF prefix has an independent source offer and SBOM. Preserve every
//! upstream license alongside the player manifest in the compressed image.

use super::*;
use crate::{inputs::field, json_bytes};
use flate2::read::GzDecoder;
use lzma_rust2::XzReader;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fmt::Write,
    fs::File,
    io::{BufReader, Read},
};

pub(super) type Files = BTreeMap<String, Vec<u8>>;
const GCC: &str = "GPL-3.0-or-later WITH GCC-exception-3.1";

fn license(archive: &Path, name: &str) -> Result<Vec<u8>> {
    let stream = BufReader::new(File::open(archive)?);
    let input: Box<dyn Read> = if archive.extension().is_some_and(|s| s == "xz") {
        Box::new(XzReader::new(stream, false))
    } else {
        Box::new(GzDecoder::new(stream))
    };
    let mut value = None;
    for entry in tar::Archive::new(input).entries()? {
        let mut entry = entry?;
        if entry.header().entry_type().is_file()
            && std::str::from_utf8(&entry.path_bytes())?
                .split_once('/')
                .is_some_and(|(_, inner)| inner == name)
        {
            ensure!(value.is_none(), "duplicate {name} in {}", archive.display());
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes)?;
            ensure!(!bytes.is_empty(), "empty {name} in {}", archive.display());
            value = Some(bytes);
        }
    }
    value.with_context(|| format!("missing {name} in {}", archive.display()))
}

fn reference(url: &str, hash: &str) -> Value {
    json!({"type":"source-distribution","url":url,"hashes":[{"alg":"SHA-256","content":hash}]})
}

pub(super) fn files(dir: &Path, sources: &Path, record: &Value) -> Result<Files> {
    let mut files = Files::new();
    for name in RECORDS {
        regular(&dir.join(name))?;
        let data = fs::read(dir.join(name))?;
        ensure!(!data.is_empty(), "empty {name}");
        files.insert(name.into(), data);
    }
    let gcc = runtime::gcc_version(std::str::from_utf8(&files["packages.txt"])?)?.to_owned();
    let sha = field(record, "sha256")?;
    let hashes = &record["sources"];
    let runtime_sha = field(hashes, RUNTIME_SOURCE)?;
    let packaging_sha = field(hashes, MUSL_PACKAGING)?;
    files.insert(
        "type2-runtime.LICENSE".into(),
        license(&sources.join(RUNTIME_SOURCE), "LICENSE")?,
    );
    let mut rows = format!(
        "| type2-runtime | {} | MIT | type2-runtime.LICENSE | {RUNTIME_SOURCE} ({runtime_sha}) |\n",
        &RUNTIME_COMMIT[..12]
    );
    let mut components = Vec::new();
    for source in &SOURCES {
        let name = source.name;
        let file = source.file;
        let text = format!("{name}.{}", source.text);
        let digest = field(hashes, file)?;
        files.insert(text.clone(), license(&sources.join(file), source.text)?);
        let mut refs = vec![reference(
            source.url.split_whitespace().next().unwrap(),
            digest,
        )];
        let mut version = source.version;
        let mut shown = version.to_owned();
        let mut origin = format!("{file} ({digest})");
        if name == "musl" {
            version = MUSL_DEV
                .strip_prefix("musl-dev-")
                .context("missing musl-dev pin")?;
            shown = format!("{version} (Alpine)");
            write!(origin, " with {MUSL_PACKAGING} ({packaging_sha})")?;
            let mut packaging = reference(
                &format!("{APORTS_REPOSITORY}/tree/{APORTS_COMMIT}/main/musl"),
                packaging_sha,
            );
            packaging["comment"] = json!(format!("Alpine's patches, offered as {MUSL_PACKAGING}"));
            refs.push(packaging);
        }
        components.push(
            json!({"type":"library","bom-ref":name,"name":name,"version":version,
            "licenses":[{"expression":source.license}],"externalReferences":refs}),
        );
        writeln!(
            rows,
            "| {name} | {shown} | {} | {text} | {origin} |",
            source.license
        )?;
    }
    writeln!(
        rows,
        "| GCC startup objects and libgcc | {gcc} (Alpine) | {GCC} | not required | not offered |"
    )?;
    components.push(
        json!({"type":"library","bom-ref":"libgcc","name":"GCC startup objects and libgcc",
        "version":gcc,"licenses":[{"expression":GCC}]}),
    );
    let dependencies: Vec<_> = components.iter().map(|c| &c["bom-ref"]).collect();
    let url = format!("{RUNTIME_REPOSITORY}/tree/{RUNTIME_COMMIT}");
    let mut dist = reference(&url, runtime_sha);
    dist["comment"] = json!(format!("offered as {RUNTIME_SOURCE}"));
    let bom = json!({"bomFormat":"CycloneDX","specVersion":"1.5","version":1,
        "metadata":{"component":{"type":"application","bom-ref":"type2-runtime","name":"AppImage type 2 runtime",
            "version":RUNTIME_COMMIT,"licenses":[{"expression":"MIT"}],"hashes":[{"alg":"SHA-256","content":sha}],
            "externalReferences":[{"type":"vcs","url":url},dist]}},
        "components":components,"dependencies":[{"ref":"type2-runtime","dependsOn":dependencies}]});
    files.insert("RUNTIME.cdx.json".into(), json_bytes(&bom)?);
    let readme = format!(
        include_str!("notices.md.in"),
        rows = rows,
        url = url,
        runtime_sha = sha,
        musl_dev = MUSL_DEV,
        musl_packaging = MUSL_PACKAGING,
        aports = APORTS_REPOSITORY,
        commit = APORTS_COMMIT
    );
    files.insert("README.md".into(), readme.into_bytes());
    Ok(files)
}
