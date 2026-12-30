// SPDX-License-Identifier: GPL-3.0-or-later

use crate::workflows::commands_in;
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, BTreeSet};

type Names = BTreeSet<String>;

pub(super) struct Contract {
    pub commands: BTreeMap<String, Names>,
    pub native: Names,
}

fn only<'a>(mut matches: impl Iterator<Item = &'a str>) -> Result<&'a str> {
    let one = matches.next().context("Missing job metadata")?;
    ensure!(matches.next().is_none(), "Ambiguous job metadata");
    Ok(one)
}

impl Contract {
    /// Inspect the small supported ci.yml layout as data. A reduced sample
    /// needs exactly the set of jobs selected by native != false.
    pub fn parse(text: &str) -> Result<Self> {
        let source = text.replace("\r\n", "\n");
        let (_, jobs) = source
            .split_once("\njobs:\n")
            .context("Missing workflow jobs")?;
        let mut names = BTreeMap::new();
        let mut commands = BTreeMap::new();
        let mut native = Names::new();
        let mut blocks = jobs.split_inclusive('\n').peekable();
        while let Some(line) = blocks.next() {
            let Some(id) = line
                .strip_prefix("  ")
                .and_then(|s| s.trim_end().strip_suffix(':'))
                .filter(|s| {
                    !s.is_empty()
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                })
            else {
                continue;
            };
            let mut body = String::new();
            while blocks.peek().is_some_and(|s| {
                s.starts_with("    ") || s.trim().is_empty() || s.trim_start().starts_with('#')
            }) {
                body.push_str(blocks.next().unwrap());
            }
            let name = only(
                body.lines()
                    .filter_map(|line| line.strip_prefix("    name: ")),
            )?;
            ensure!(
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b" _-".contains(&b))
                    && names.insert(id, name.to_owned()).is_none(),
                "Invalid job name"
            );
            let required = commands_in(&body, false)
                .with_context(|| format!("Inspect {name} commands in ci.yml"))?;
            ensure!(
                commands.insert(name.to_owned(), required).is_none(),
                "Duplicate job name"
            );
            if body
                .lines()
                .any(|s| s == "    if: needs.scope.outputs.native != 'false'")
            {
                native.insert(name.to_owned());
            }
        }
        let needs = only(
            jobs.lines()
                .filter_map(|s| s.strip_prefix("    needs: [")?.strip_suffix(']')),
        )?;
        ensure!(
            names.remove("required").as_deref() == Some("Required")
                && !native.is_empty()
                && names.get("scope").is_some_and(|n| !native.contains(n))
                && needs.split(", ").collect::<BTreeSet<_>>() == names.keys().copied().collect()
                && needs.split(", ").count() == names.len(),
            "Inspect the trusted CI layout"
        );
        Ok(Self { commands, native })
    }
}
