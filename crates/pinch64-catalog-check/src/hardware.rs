// SPDX-License-Identifier: GPL-3.0-or-later

//! Compare the exact-image tables with the cleared research records. The
//! content digest binds port values as well as keys. An optional local scan
//! reports only *documented* digests and titles, never names of input files.

use crate::rust;
use anyhow::{Context, Result, anyhow, bail, ensure};
use pinch64_artifacts::{cartridge, digest, hash_hex};
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;
use std::fs;
use std::path::Path;
use syn::{Expr, ItemConst};

struct Table {
    section: &'static str,
    prefix: &'static str,
    name: &'static str,
}
const TABLES: [Table; 2] = [
    Table {
        section: "Expansion Pak requirements",
        prefix: "REQUIRED_MEMORY",
        name: "memory-requirements",
    },
    Table {
        section: "Controller accessory recommendations",
        prefix: "AUTO_PAKS",
        name: "controller-accessories",
    },
];

fn ports(expr: &Expr) -> Result<String> {
    let mut names = Vec::new();
    for item in rust::array(expr, 4)? {
        let Expr::Path(path) = item else {
            bail!("Expected an AutoPak variant")
        };
        let parts = &path.path.segments;
        ensure!(
            parts.len() == 2 && parts[0].ident == "AutoPak",
            "Expected an AutoPak variant"
        );
        let name = parts[1].ident.to_string();
        ensure!(
            matches!(
                name.as_str(),
                "Empty" | "OptionalRumble" | "ControllerSave" | "PossibleSave"
            ),
            "Unrecognized AutoPak variant"
        );
        names.push(name);
    }
    ensure!(
        names.iter().any(|s| s != "Empty"),
        "Empty accessory recommendation"
    );
    Ok(names.join(","))
}

fn table_rows(table: &Table, values: &HashMap<String, &ItemConst>) -> Result<(u64, Vec<String>)> {
    let prefix = format!("{}_V", table.prefix);
    let tables: Vec<_> = values
        .iter()
        .filter_map(|(name, item)| Some((name.strip_prefix(&prefix)?.parse::<u64>().ok()?, *item)))
        .collect();
    ensure!(
        tables.len() == 1,
        "{} has {} versions, expected 1",
        table.prefix,
        tables.len()
    );
    let (version, item) = tables[0];
    let Expr::Array(entries) = rust::resolve(&item.expr, values)? else {
        bail!("Expected a table array")
    };
    let mut rows: Vec<String> = Vec::new();
    for entry in &entries.elems {
        let (key, value) = if table.prefix == "AUTO_PAKS" {
            let (key, value) = rust::pair(entry)?;
            (key, Some(ports(rust::resolve(value, values)?)?))
        } else {
            (entry, None)
        };
        let bytes = rust::array(rust::resolve(key, values)?, 32)?
            .into_iter()
            .map(|expr| Ok(u8::try_from(rust::number(expr)?)?))
            .collect::<Result<Vec<_>>>()?;
        let hex = hash_hex(bytes);
        ensure!(
            rows.last().is_none_or(|last| &last[..64] < hex.as_str()),
            "Keys are not strictly ordered and unique"
        );
        rows.push(match value {
            Some(v) => format!("{hex} {v}"),
            None => hex,
        });
    }
    Ok((version, rows))
}

struct Record {
    title: String,
    hash: Option<String>,
    size: Option<u64>,
    link: Option<String>,
}

struct Section {
    version: u64,
    digest: String,
    records: Vec<String>,
}

type Records = BTreeMap<String, Record>;

fn parse_doc(text: &str) -> Result<(BTreeMap<String, Section>, Records)> {
    let mut sections = BTreeMap::new();
    let mut records = BTreeMap::new();
    let fenced = Regex::new(r"(?ms)^```.*?^```[^\n]*$")?;
    let text = text.replace("\r\n", "\n");
    let stripped = fenced.replace_all(&text, "");
    let headings = Regex::new(r"(?m)^## ")?;
    let titles = Regex::new(r"(?m)^### ")?;
    let version =
        Regex::new(r"\[[^\]]*?\bv([0-9]+)\]\(\.\./crates/pinch64-host/src/cartridge\.rs\)")?;
    let content = Regex::new(r"[Cc]ontent SHA-256 `([a-f0-9]{64})`")?;
    let bullets = Regex::new(r"(?m)^- ")?;
    let anchor = Regex::new(r"[^\w\- ]")?;
    let key = Regex::new(r"`([a-f0-9]{64})`")?;
    let size = Regex::new(r"(?:^|[^0-9,])([0-9]{1,3}(?:,[0-9]{3})*) bytes")?;
    let link = Regex::new(r"\]\(#([\w-]+)\)")?;
    for block in headings.split(&stripped).skip(1) {
        let (heading, body) = block.split_once('\n').unwrap_or((block, ""));
        let heading = heading.trim();
        if !TABLES.iter().any(|table| table.section == heading) {
            continue;
        }
        let mut parts = titles.split(body);
        let intro = parts
            .next()
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let mut section = Section {
            version: version
                .captures(&intro)
                .with_context(|| format!("{heading}: missing version link"))?[1]
                .parse()?,
            digest: content
                .captures(&intro)
                .with_context(|| format!("{heading}: missing content SHA-256"))?[1]
                .to_owned(),
            records: Vec::new(),
        };
        for entry in parts {
            let (title, details) = entry.split_once('\n').unwrap_or((entry, ""));
            let title = title.trim();
            let id = anchor
                .replace_all(&title.to_lowercase(), "")
                .replace(' ', "-");
            ensure!(
                !id.is_empty() && !records.contains_key(&id),
                "{title} has an empty or duplicate anchor"
            );
            let identities: Vec<_> = bullets
                .split(details)
                .skip(1)
                .filter(|s| s.starts_with("**Identity"))
                .collect();
            ensure!(
                identities.len() == 1,
                "{title} has {} identity bullets",
                identities.len()
            );
            let identity = identities[0];
            let mut digests: BTreeSet<_> = key
                .captures_iter(identity)
                .map(|c| c[1].to_owned())
                .collect();
            ensure!(digests.len() <= 1, "{title} names more than one digest");
            let record = Record {
                title: title.to_owned(),
                hash: digests.pop_first(),
                size: size
                    .captures(identity)
                    .map(|c| c[1].replace(',', "").parse())
                    .transpose()?,
                link: link.captures(identity).map(|c| c[1].to_owned()),
            };
            records.insert(id.clone(), record);
            section.records.push(id);
        }
        ensure!(
            sections.insert(heading.to_owned(), section).is_none(),
            "Duplicate section {heading}"
        );
    }
    Ok((sections, records))
}

type Catalog = BTreeMap<String, Vec<(String, u64)>>;

fn build(source: &str, doc: &str) -> Result<(String, Catalog)> {
    let file = rust::parse(source)?;
    let values = rust::constants(&file)?;
    let (sections, records) = parse_doc(doc)?;
    let mut canonical = String::new();
    let mut catalog = Catalog::new();
    for table in TABLES {
        let name = table.name;
        let (version, rows) = table_rows(&table, &values).context(name)?;
        let section = sections
            .get(table.section)
            .with_context(|| format!("Missing section {}", table.section))?;
        ensure!(
            section.version == version,
            "{name}: Rust v{version}, documentation v{}",
            section.version
        );
        let content: String = rows.iter().map(|row| format!("{row}\n")).collect();
        let hash = digest(content.as_bytes());
        ensure!(
            hash == section.digest,
            "{name}: content SHA-256 {hash}, documentation {}",
            section.digest
        );
        let mut by_digest = BTreeMap::new();
        for id in &section.records {
            let record = &records[id];
            let title = &record.title;
            let target = if record.hash.is_some() {
                record
            } else {
                record
                    .link
                    .as_ref()
                    .and_then(|anchor| records.get(anchor))
                    .with_context(|| format!("{title} has no resolved identity"))?
            };
            let key = target
                .hash
                .as_deref()
                .with_context(|| format!("{title} names no single digest"))?;
            let size = target
                .size
                .with_context(|| format!("{title} states no size like '4,096 bytes'"))?;
            ensure!(
                record.size.is_none_or(|n| n == size),
                "{title} has inconsistent sizes"
            );
            ensure!(
                by_digest.insert(key, (title, size)).is_none(),
                "{name}: {key} has multiple records"
            );
        }
        writeln!(canonical, "{name} v{version} content {hash}")?;
        for row in rows {
            let key = &row[..64];
            let (title, size) = by_digest
                .remove(key)
                .with_context(|| format!("{name}: {key} has no record"))?;
            writeln!(canonical, "{row} {title}")?;
            catalog
                .entry(key.to_owned())
                .or_default()
                .push((title.clone(), size));
        }
        if let Some((title, _)) = by_digest.values().next() {
            bail!("{name}: record {title} is not in the table");
        }
    }
    Ok((canonical, catalog))
}

fn reproduce(directory: &Path, catalog: &Catalog) -> Result<(String, Vec<String>)> {
    let entries =
        fs::read_dir(directory).map_err(|_| anyhow!("images directory not found or unreadable"))?;
    let mut found = BTreeMap::new();
    let mut unreadable = 0;
    for file in entries {
        let inspect = || -> Result<()> {
            let file = file?;
            if !file.file_type()?.is_file() {
                return Ok(());
            }
            let size = file.metadata()?.len();
            if let Some((_, hash)) = cartridge::identify(&file.path())?
                && catalog.contains_key(&hash)
            {
                found.insert(hash, size);
            }
            Ok(())
        };
        if inspect().is_err() {
            unreadable += 1;
        }
    }
    let mut errors = Vec::new();
    if unreadable > 0 {
        errors.push(format!("files that could not be read: {unreadable}"));
    }
    let mut report = String::new();
    for (key, records) in catalog {
        let titles = records
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(" / ");
        if let Some(actual) = found.get(key) {
            let sizes = records
                .iter()
                .map(|(_, size)| *size)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            if sizes != [*actual] {
                errors.push(format!("{titles}: {actual} bytes, documented {sizes:?}"));
            }
            writeln!(report, "reproduced {key} {titles}")?;
        } else {
            writeln!(report, "absent {key} {titles}")?;
        }
    }
    Ok((report, errors))
}

pub fn check(rust: &Path, doc: &Path, images: Option<&Path>) -> Result<()> {
    let (canonical, catalog) = build(&fs::read_to_string(rust)?, &fs::read_to_string(doc)?)?;
    print!("{canonical}");
    if let Some(directory) = images {
        let (report, errors) = reproduce(directory, &catalog)?;
        print!("{report}");
        ensure!(errors.is_empty(), "{}", errors.join("\n"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"
const QUOTE:u8=b'"';
const NOTE:&str="https://example.invalid/;";
const REQUIRED_MEMORY_V1: &[[u8;32]] = &[
    FIRST, // semicolon; and comment
    [0x22; 32],
];
/* A block comment with a semicolon; */
const AUTO_PAKS_V1: &[([u8;32],[AutoPak;4])] = &[
    (FIRST, PORTS),
    ([0x33;32], [AutoPak::OptionalRumble;4]),
];
const FIRST:[u8;32]=[0x11;32];
const PORTS:[AutoPak;4]=[AutoPak::OptionalRumble,AutoPak::Empty,AutoPak::Empty,AutoPak::Empty];
"#;

    fn document() -> String {
        let (a, b, c) = ("11".repeat(32), "22".repeat(32), "33".repeat(32));
        let memory = digest(format!("{a}\n{b}\n").as_bytes());
        let paks = digest(format!("{a} OptionalRumble,Empty,Empty,Empty\n{c} OptionalRumble,OptionalRumble,OptionalRumble,OptionalRumble\n").as_bytes());
        format!(
            r#"## Expansion Pak requirements

The resolver embeds [memory requirements
v1](../crates/pinch64-host/src/cartridge.rs).
Content SHA-256 `{memory}`.

```md
### Fenced example
```

### Alpha's image
- **Evidence.** `{b}`, 64 bytes.
- **Identity.** `{a}`,
  4,096 bytes.
### Beta
- **Identity.** `{b}`, 4,096 bytes.

## Controller accessory recommendations

[Accessories v1](../crates/pinch64-host/src/cartridge.rs)
content SHA-256 `{paks}`.
### Alpha rumble
- **Identity.** Use [same image](#alphas-image).
### Gamma
- **Identity.** `{c}`, 4,096 bytes.

## Other section
### Beta
- **Identity.** `{c}`.
"#
        )
    }

    #[test]
    fn canonical_output_resolves_named_constants_cross_references_and_fences() {
        let (text, catalog) = build(SOURCE, &document()).unwrap();
        assert_eq!(catalog.len(), 3);
        assert_eq!(
            catalog[&"11".repeat(32)],
            [
                ("Alpha's image".into(), 4096),
                ("Alpha rumble".into(), 4096)
            ]
        );
        assert_eq!(text.lines().count(), 6);
        assert!(text.contains("OptionalRumble,Empty,Empty,Empty Alpha rumble\n"));
    }

    #[test]
    fn malformed_versions_expressions_and_keys_fail_before_digest_comparison() {
        for (old, new) in [
            ("AUTO_PAKS_V1", "OTHER"),
            ("FIRST, PORTS", "FIRST, OTHER"),
            ("FIRST, PORTS", "FIRST, PORTS+1"),
            ("[0x11;32]", "FIRST"),
            ("[0x11;32]", "[0x11;31]"),
            ("[0x11;32]", "[256;32]"),
            ("[0x22; 32]", "FIRST"),
            ("[0x22; 32]", "[0;32]"),
            ("FIRST, PORTS", "FIRST, PORTS, PORTS"),
            ("FIRST, PORTS", "FIRST, [AutoPak::Unknown;4]"),
            ("FIRST, PORTS", "FIRST, [AutoPak::Empty;4]"),
            ("FIRST, PORTS", "FIRST, [AutoPak::OptionalRumble;3]"),
            ("FIRST, PORTS", "FIRST, [7;4]"),
        ] {
            let message = format!(
                "{:#}",
                build(&SOURCE.replace(old, new), &document()).unwrap_err()
            );
            assert!(
                !message.contains("content SHA-256"),
                "{old} -> {new}: {message}"
            );
        }
        let more = format!("{SOURCE}\nconst AUTO_PAKS_V2: &[u8]=&[];");
        assert!(format!("{:#}", build(&more, &document()).unwrap_err()).contains("2 versions"));
    }

    #[test]
    fn port_changes_need_a_documented_digest() {
        let message = build(
            &SOURCE.replace("OptionalRumble", "ControllerSave"),
            &document(),
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("controller-accessories: content SHA-256"));
    }

    #[test]
    fn require_one_identity_per_key_a_resolved_digest_and_formatted_size() {
        let doc = document();
        let a = "11".repeat(32);
        let b = "22".repeat(32);
        let c = "33".repeat(32);
        for bad in [
            doc.replace("v1]", "v2]"),
            doc.replace("## Controller", "## Other"),
            doc.replace("### Beta", "### Alpha's image"),
            doc.replace("**Identity", "**Source"),
            doc.replace("**Identity.**", "**Identity.**\n- **Identity.**"),
            doc.replace("4,096 bytes", "4096 bytes"),
            doc.replace("#alphas-image", "#missing"),
            doc.replace(&b, &a),
            doc.replace(&b, &c),
            doc.replace(&a, &format!("{a}` or `{b}")),
            doc.replace(
                "## Other section",
                &format!("### New\n- **Identity.** `{b}`, 4,096 bytes.\n## Other section"),
            ),
        ] {
            assert!(build(SOURCE, &bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn synthetic_images_report_only_cleared_titles_and_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let mut bytes = vec![0; 4096];
        bytes[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        let hash = digest(&bytes);
        let mut catalog = Catalog::from([
            (hash.clone(), vec![("Image".into(), 4096)]),
            ("ff".repeat(32), vec![("Miss".into(), 4096)]),
        ]);
        fs::write(dir.path().join("private.unknown"), vec![0; 4096]).unwrap();
        for unit in [1, 2, 4] {
            let mut converted = bytes.clone();
            for part in converted.chunks_exact_mut(unit) {
                part.reverse();
            }
            fs::write(dir.path().join("private.bin"), &converted).unwrap();
            let (text, errors) = reproduce(dir.path(), &catalog).unwrap();
            assert!(errors.is_empty());
            assert_eq!(
                text,
                format!("reproduced {hash} Image\nabsent {} Miss\n", "ff".repeat(32))
            );
        }
        catalog.get_mut(&hash).unwrap()[0].1 = 1024;
        assert_eq!(
            reproduce(dir.path(), &catalog).unwrap().1,
            ["Image: 4096 bytes, documented [1024]"]
        );
        let error = reproduce(&dir.path().join("private-dir"), &catalog).unwrap_err();
        assert!(!error.to_string().contains("private"));
    }

    #[test]
    fn bundled_research_and_product_tables_agree() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let source = fs::read_to_string(root.join("crates/pinch64-host/src/cartridge.rs")).unwrap();
        let doc = fs::read_to_string(root.join("docs/HARDWARE_RESEARCH.md")).unwrap();
        assert!(!build(&source, &doc).unwrap().1.is_empty());
    }
}
