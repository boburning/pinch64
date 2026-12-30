// SPDX-License-Identifier: GPL-3.0-or-later

//! Reproduce the save and rumble subsets from two independent, exact local
//! snapshots of ares mia/medium/nintendo-64.cpp. Conditional behavior still
//! needs manual review, even when the set of IDs agrees.

use crate::rust;
use anyhow::{Context, Result, bail, ensure};
use pinch64_artifacts::digest;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::ExitCode;
use syn::{Expr, Item, Lit, Pat, Stmt, Type, UnOp};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Save,
    Rumble,
}
impl Kind {
    fn fingerprint(self) -> &'static str {
        match self {
            // 99a40a48677075c4b6b120ef69c656fe48fbed98, lines 292–749.
            Self::Save => "78dd779ccf6d7adcfc3fdcbf7dbf6016093b20b5390ce18c573f6773e8b73d4d",
            // v134
            Self::Rumble => "37bd9096162e25f22ea6a88f8300cec57cd7cceb738c7d54b8dee7a370bab9f5",
        }
    }
}

#[derive(Default)]
struct Table {
    rows: BTreeMap<String, String>,
    conditional: BTreeSet<String>,
}

fn save_chip(body: &str) -> Result<Option<&'static str>> {
    let flash = if body.contains(r#"flashModel = "MX29L1100""#) {
        "MX"
    } else {
        "F"
    };
    let mut result = None;
    for (pattern, chip) in [
        ("eeprom = 512", "E4"),
        ("eeprom = 2_KiB", "E16"),
        ("sram = 32_KiB", "S32"),
        ("sram = 96_KiB", "S96"),
        ("flash = 128_KiB", flash),
    ] {
        if body.contains(pattern) {
            ensure!(result.replace(chip).is_none(), "more than one save chip");
        }
    }
    Ok(result)
}

fn parse_ares(kind: Kind, lines: &str) -> Result<Table> {
    let mut result = Table::default();
    let same_line = Regex::new(r#"^\s*if\(id == "(\w{3})"\)\s*\{([^}]*)\}"#)?;
    let block = Regex::new(r#"^(\s*)if\(id == "(\w{3})"\)\s*\{\s*$"#)?;
    let guarded = Regex::new(r#"^\s*if\(id == "(\w{3})"\s*&&"#)?;
    let save = Regex::new(r"\b(?:eeprom|sram|flash) = ")?;
    let mut input = lines.lines();
    while let Some(line) = input.next() {
        if let Some(c) = same_line.captures(line) {
            let id = &c[1];
            let body = &c[2];
            let chip = match kind {
                Kind::Save => save_chip(body)?,
                Kind::Rumble => {
                    (body.contains("rpak = true") && save.is_match(body)).then_some("rumble")
                }
            };
            if let Some(chip) = chip {
                ensure!(
                    result
                        .rows
                        .insert(id.into(), chip.into())
                        .is_none_or(|prior| prior == chip),
                    "{id} has two save chips"
                );
            }
        } else if let Some(c) = block.captures(line) {
            let mut rumble = false;
            let end = format!("{}}}", &c[1]);
            loop {
                let inner = input.next().context("Unclosed ares condition")?;
                if inner.starts_with(&end) {
                    break;
                }
                rumble |= inner.contains("rpak = true");
            }
            if kind == Kind::Save || rumble {
                result.conditional.insert(c[2].into());
            }
        } else if kind == Kind::Save {
            if let Some(c) = guarded.captures(line) {
                result.conditional.insert(c[1].into());
            } else {
                ensure!(
                    !line.contains("id =="),
                    "unrecognized entry in pinned range"
                );
            }
        }
    }
    Ok(result)
}

fn id(literal: &Lit) -> Result<String> {
    if let Lit::ByteStr(value) = literal {
        let bytes = value.value();
        ensure!(
            bytes.len() == 3 && bytes.iter().all(|b| b.is_ascii_alphanumeric()),
            "Expected a three-character board ID"
        );
        return Ok(String::from_utf8(bytes)?);
    }
    bail!("Expected a byte string board ID")
}

fn lookup(pattern: &Pat, ids: &mut BTreeSet<String>) -> Result<()> {
    match pattern {
        Pat::Guard(guard) => lookup(&guard.pat, ids)?,
        Pat::Lit(value) => {
            ids.insert(id(&value.lit)?);
        }
        Pat::Or(alternatives) => {
            for pat in &alternatives.cases {
                lookup(pat, ids)?;
            }
        }
        _ => bail!("Conditional lookup has an unrecognized pattern"),
    }
    Ok(())
}

fn parse_rust(kind: Kind, text: &str) -> Result<Table> {
    let (constant, function) = match kind {
        Kind::Save => ("BOARDS", "retail_save"),
        Kind::Rumble => ("GAMES", "uses_rumble"),
    };
    let file = rust::parse(text)?;
    let values = rust::constants(&file)?;
    let table = values
        .get(constant)
        .with_context(|| format!("Missing {constant}"))?;
    let Type::Array(ty) = table.ty.as_ref() else {
        bail!("Invalid type for {constant}")
    };
    let Expr::Array(rows) = table.expr.as_ref() else {
        bail!("Invalid table {constant}")
    };
    ensure!(
        rust::number(&ty.len)? == rows.elems.len(),
        "{constant} has an unrecognized form or length"
    );
    let mut result = Table::default();
    for entry in &rows.elems {
        let (key, chip) = if kind == Kind::Save {
            let (key, chip) = rust::pair(entry)?;
            let Expr::Path(name) = chip else {
                bail!("Unrecognized form in {constant}")
            };
            (
                key,
                name.path
                    .get_ident()
                    .context("Expected a save constant")?
                    .to_string(),
            )
        } else {
            (entry, "rumble".into())
        };
        let Expr::Unary(value) = key else {
            bail!("Expected a board ID")
        };
        ensure!(matches!(value.op, UnOp::Deref(_)), "Expected *b\"ID\"");
        let Expr::Lit(literal) = value.expr.as_ref() else {
            bail!("Expected a literal board ID")
        };
        let key = id(&literal.lit)?;
        ensure!(
            result
                .rows
                .last_key_value()
                .is_none_or(|(previous, _)| previous < &key),
            "{constant} keys are not strictly ordered"
        );
        result.rows.insert(key, chip);
    }
    let mut functions = file.items.iter().filter_map(|item| match item {
        Item::Fn(f) if f.sig.ident == function => Some(f),
        _ => None,
    });
    let lookup_fn = functions
        .next()
        .with_context(|| format!("Missing {function}"))?;
    ensure!(
        functions.next().is_none(),
        "Repeated {function} definitions"
    );
    let Some(Stmt::Expr(Expr::Match(lookup_expr), _)) = lookup_fn.block.stmts.last() else {
        bail!("Missing match in {function}")
    };
    let (fallback, arms) = lookup_expr
        .arms
        .split_last()
        .context("Missing table lookup")?;
    ensure!(
        matches!(fallback.pat, Pat::Wild(_)),
        "Missing default arm in {function}"
    );
    for arm in arms {
        lookup(&arm.pat, &mut result.conditional)?;
    }
    Ok(result)
}

fn compare(kind: Kind, expected: &Table, actual: &Table) -> Vec<String> {
    let mut errors = Vec::new();
    if kind == Kind::Save {
        for id in expected
            .rows
            .keys()
            .chain(actual.rows.keys())
            .collect::<BTreeSet<_>>()
        {
            let wanted = expected.rows.get(id).map_or("absent", String::as_str);
            let found = actual.rows.get(id).map_or("absent", String::as_str);
            if wanted != found {
                errors.push(format!("{id}: ares {wanted}, Rust {found}"));
            }
        }
        for id in expected
            .conditional
            .symmetric_difference(&actual.conditional)
        {
            let side = if expected.conditional.contains(id) {
                "ares"
            } else {
                "Rust"
            };
            errors.push(format!("{id}: conditional only in {side}"));
        }
        for id in &expected.conditional {
            if actual.rows.contains_key(id) {
                errors.push(format!(
                    "{id}: conditional in ares but unconditional in BOARDS"
                ));
            }
        }
    } else {
        let keys = |table: &Table| table.rows.keys().cloned().collect::<BTreeSet<_>>();
        for (kind, a, b) in [
            ("game", &keys(expected), &keys(actual)),
            ("conditional ID", &expected.conditional, &actual.conditional),
        ] {
            for (left, right, side) in [(a, b, "ares"), (b, a, "Rust")] {
                for id in left.difference(right) {
                    errors.push(format!("{id}: {kind} only in {side}"));
                }
            }
        }
    }
    errors
}

pub fn verify(kind: Kind, source: &Path, rust: &Path) -> Result<ExitCode> {
    let data = fs::read(source)?;
    let hash = digest(&data);
    if hash != kind.fingerprint() {
        eprintln!(
            "{}: SHA-256 {hash}, expected {}",
            source.display(),
            kind.fingerprint()
        );
        return Ok(ExitCode::from(2));
    }
    let text = std::str::from_utf8(&data)?;
    let range;
    let lines = if kind == Kind::Save {
        range = text
            .lines()
            .skip(291)
            .take(749 - 291)
            .collect::<Vec<_>>()
            .join("\n");
        range.as_str()
    } else {
        text
    };
    let upstream = parse_ares(kind, lines)?;
    let actual = parse_rust(kind, &fs::read_to_string(rust)?)?;
    let errors = compare(kind, &upstream, &actual);
    if !errors.is_empty() {
        println!("{}", errors.join("\n"));
        return Ok(ExitCode::FAILURE);
    }
    let what = if kind == Kind::Save {
        "unconditional boards"
    } else {
        "games"
    };
    println!(
        "match: {} {what}, {} conditional IDs",
        actual.rows.len(),
        actual.conditional.len()
    );
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Authored excerpts in the shape of each independent pinned source.
    const SAVE_ARES: &str = r#"  if(id == "AAA") {eeprom = 512; cpak = true;}
  if(id == "BBB") {sram = 32_KiB;}
  if(id == "CCC") {flash = 128_KiB; flashModel = "MX29L1100"; rpak = true;}
  if(id == "DDD") {flash = 128_KiB; flashModel = "Unknown";}
  if(id == "EEE") {rpak = true;}
  if(id == "AAA") {cpak = true;}
  if(id == "FFF") {
    if(region_code == 'J') {sram = 32_KiB;}
    eeprom = 2_KiB;
  }
  if(id == "GGG" && region_code == 'J') {eeprom = 512;}
"#;
    const SAVE_RUST: &str = r#"const BOARDS: [([u8; 3], SaveConfiguration); 4] = [
    (*b"AAA", E4), (*b"BBB", S32), (*b"CCC", MX), (*b"DDD", F),
];
pub(crate) fn retail_save(id: [u8; 3], region: u8, revision: u8) -> Option<SaveConfiguration> {
    match &id {
        b"FFF" if japan => Some(S32),
        b"FFF" => Some(E16),
        b"GGG" if japan => Some(E4),
        _ => BOARDS.binary_search_by_key(&id, |&(board, _)| board).ok().map(|i| BOARDS[i].1),
    }
}
"#;
    const RUMBLE_ARES: &str = r#"  if(id == "AAA") {eeprom = 512; rpak = true;}
  if(id == "BBB") {sram = 32_KiB; cpak = true;}
  if(id == "CCC") {cpak = true; rpak = true;}
  if(id == "DDD") {flash = 128_KiB; cpak = true; rpak = true;}
  if(id == "EEE") {
    if(region_code == 'J') {eeprom = 2_KiB; rpak = true;}
    else {cpak = true;}
  }
  if(id == "FFF") {
    eeprom = 512;
  }
"#;
    const RUMBLE_RUST: &str = r#"const GAMES: [[u8; 3]; 2] = [
    *b"AAA", *b"DDD",
];
pub(crate) fn uses_rumble(id: [u8; 3], region: u8, revision: u8) -> bool {
    match &id {
        b"EEE" => region == b'J',
        _ => GAMES.binary_search(&id).is_ok(),
    }
}
"#;

    #[test]
    fn matching_tables_keep_conditional_arms_separate() {
        for (kind, cpp, rust, rows, conditional) in [
            (Kind::Save, SAVE_ARES, SAVE_RUST, 4, 2),
            (Kind::Rumble, RUMBLE_ARES, RUMBLE_RUST, 2, 1),
        ] {
            let a = parse_ares(kind, cpp).unwrap();
            let b = parse_rust(kind, rust).unwrap();
            assert_eq!((a.rows.len(), a.conditional.len()), (rows, conditional));
            assert!(compare(kind, &a, &b).is_empty());
        }
    }

    #[test]
    fn reject_conflicting_or_ambiguous_upstream_entries() {
        for bad in [
            r#"if(id == "AAA") {eeprom = 2_KiB;}"#,
            r#"if(id == "BBB") {eeprom = 512; sram = 32_KiB;}"#,
            r#"if(id == "ZZZ") {"#,
            r#"if(id == other) {flash = 128_KiB;}"#,
        ] {
            assert!(parse_ares(Kind::Save, &format!("{SAVE_ARES}\n{bad}")).is_err());
        }
    }

    #[test]
    fn reject_bad_rust_shapes_duplicate_or_misordered_rows() {
        for (kind, source) in [(Kind::Save, SAVE_RUST), (Kind::Rumble, RUMBLE_RUST)] {
            for bad in [
                source.replace("AAA", "DDD"),
                source.replace("AAA", "ZZZ"),
                source.replace("*b\"AAA\"", "UNKNOWN"),
                source.replace("; 4]", "; 2]").replace("; 2]", "; 7]"),
                source.replace("_ =>", "foo =>"),
            ] {
                assert!(parse_rust(kind, &bad).is_err());
            }
        }
    }

    #[test]
    fn report_both_sides_of_changed_ids_and_changed_chips() {
        let expected = parse_ares(Kind::Save, SAVE_ARES).unwrap();
        let actual = parse_rust(
            Kind::Save,
            &SAVE_RUST.replace("E4", "E16").replace("GGG", "HHH"),
        )
        .unwrap();
        assert_eq!(
            compare(Kind::Save, &expected, &actual),
            [
                "AAA: ares E4, Rust E16",
                "GGG: conditional only in ares",
                "HHH: conditional only in Rust"
            ]
        );
        let expected = parse_ares(Kind::Rumble, RUMBLE_ARES).unwrap();
        let actual = parse_rust(
            Kind::Rumble,
            &RUMBLE_RUST.replace("AAA", "BBB").replace("EEE", "FFF"),
        )
        .unwrap();
        assert_eq!(
            compare(Kind::Rumble, &expected, &actual),
            [
                "AAA: game only in ares",
                "BBB: game only in Rust",
                "EEE: conditional ID only in ares",
                "FFF: conditional ID only in Rust"
            ]
        );
    }

    #[test]
    fn read_the_real_tables_without_building_the_emulator() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        for (kind, file, rows, arms) in [
            (Kind::Save, "pinch64-core/src/save_boards.rs", 176, 8),
            (Kind::Rumble, "pinch64-host/src/rumble_games.rs", 114, 6),
        ] {
            let source = fs::read_to_string(root.join(file)).unwrap();
            let table = parse_rust(kind, &source).unwrap();
            assert_eq!((table.rows.len(), table.conditional.len()), (rows, arms));
        }
    }
}
