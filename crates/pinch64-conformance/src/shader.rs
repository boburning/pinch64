// SPDX-License-Identifier: GPL-3.0-or-later

//! Keep the generated bank and Khronos validation independent. In particular,
//! an aliased storage32 module must meet the least demanding request's limits.

use crate::process;
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    process::{Command, Output},
};

const DEFAULT: &str = "crates/pinch64-rdp/generated/slangmosh.hpp";

#[derive(clap::Args)]
pub struct Options {
    /// Generated slangmosh header. Defaults to the standard bank.
    #[arg(default_value = DEFAULT)]
    bank: PathBuf,
    /// Also check reflection, resolver, widths and capabilities with spirv-dis.
    #[arg(long)]
    storage32: bool,
}

#[derive(Debug, PartialEq)]
struct Interface {
    resolver: String,
    reflection: Vec<Vec<u8>>,
}

struct Module {
    name: String,
    offset: usize,
    bytes: Vec<u8>,
    subgroup_only: bool,
}

/// Remove the generated array from the interface text. Reject unrecognized
/// tokens instead of silently dropping words and shifting later ranges.
fn array(source: &mut String, declaration: &str) -> Result<Vec<u32>> {
    let start = source
        .find(declaration)
        .with_context(|| format!("expected {declaration}"))?;
    let (values, rest) = source[start + declaration.len()..]
        .trim_start()
        .strip_prefix('=')
        .and_then(|s| s.trim_start().strip_prefix('{'))
        .and_then(|s| s.split_once("};"))
        .context("invalid embedded array")?;
    let words = values
        .trim_end()
        .strip_suffix(',')
        .context("missing trailing comma")?
        .split(',')
        .map(|word| {
            let digits = word
                .trim()
                .strip_prefix("0x")
                .context("expected hexadecimal word")?;
            let digits = digits.strip_suffix('u').unwrap_or(digits);
            ensure!(
                digits.len() <= 8 && digits.bytes().all(|c| c.is_ascii_hexdigit()),
                "invalid bank word"
            );
            Ok(u32::from_str_radix(digits, 16)?)
        })
        .collect::<Result<_>>()?;
    source.replace_range(start..source.len() - rest.len(), "");
    Ok(words)
}

fn requests() -> Regex {
    Regex::new(concat!(
        r"this->([\w\[\]]+)\s*=\s*device\.request_(?:program|shader)",
        r"\(spirv_bank\s*\+\s*([0-9]+)\s*,\s*([0-9]+)\s*,\s*&layout\);"
    ))
    .unwrap()
}

fn modules(source: &mut String) -> Result<Vec<Module>> {
    let words = array(source, "static const uint32_t spirv_bank[]")?;
    let mut seen = 0;
    let mut end = 0;
    let mut ranges = BTreeMap::new();
    for request in requests().captures_iter(source) {
        let full = request.get(0).unwrap();
        let condition = format!("resolver(\"{}\", \"SUBGROUP\") == 1", &request[1]);
        let offset: usize = request[2].parse()?;
        let size: usize = request[3].parse()?;
        let (names, subgroup) = ranges
            .entry((offset, size))
            .or_insert_with(|| (BTreeSet::new(), true));
        names.insert(request[1].to_owned());
        *subgroup &= source[end..full.start()].contains(&condition);
        end = full.end();
        seen += 1;
    }
    ensure!(
        seen > 0 && Regex::new(r"\bspirv_bank\b")?.find_iter(source).count() == seen,
        "expected every shader request to identify a bank range"
    );
    end = 0;
    let mut result = Vec::with_capacity(ranges.len());
    for ((offset, size), (names, subgroup_only)) in ranges {
        ensure!(
            offset == end && size >= 20 && size % 4 == 0 && size / 4 <= words.len() - end,
            "invalid or noncontiguous module range at word {offset}"
        );
        end += size / 4;
        result.push(Module {
            name: names.into_iter().collect::<Vec<_>>().join(", "),
            offset,
            bytes: words[offset..end]
                .iter()
                .flat_map(|w| w.to_le_bytes())
                .collect(),
            subgroup_only,
        });
    }
    ensure!(
        end == words.len(),
        "shader requests do not cover the whole bank"
    );
    Ok(result)
}

fn interface(mut source: String) -> Result<Interface> {
    let bytes = array(&mut source, "static const uint8_t reflection_bank[]")?
        .into_iter()
        .map(u8::try_from)
        .collect::<Result<Vec<_>, _>>()?;
    let mut reflection = Vec::new();
    let reference = Regex::new(r"reflection_bank \+ ([0-9]+), ([0-9]+)")?;
    for record in reference.captures_iter(&source) {
        let start: usize = record[1].parse()?;
        let size: usize = record[2].parse()?;
        ensure!(
            size != 0 && start <= bytes.len() && size <= bytes.len() - start,
            "invalid reflection range"
        );
        reflection.push(bytes[start..start + size].to_vec());
    }
    ensure!(
        reflection.len() == requests().find_iter(&source).count(),
        "expected reflection for each request"
    );
    let shape = reference.replace_all(&source, "reflection_record");
    let resolver =
        Regex::new(r"spirv_bank \+ [0-9]+, [0-9]+,")?.replace_all(&shape, "module_range,");
    Ok(Interface {
        resolver: resolver.into_owned(),
        reflection,
    })
}

fn storage_limits(report: &str, subgroup: bool) -> Result<()> {
    let mut has_shader = false;
    let mut caps = BTreeSet::new();
    let mut widths = BTreeSet::new();
    for line in report.lines() {
        let words = line.split_whitespace().collect::<Vec<_>>();
        match words.as_slice() {
            ["OpCapability", "Shader"] => has_shader = true,
            ["OpCapability", "ImageQuery" | "SampledBuffer"] => {}
            [
                "OpCapability",
                "GroupNonUniform"
                | "GroupNonUniformVote"
                | "GroupNonUniformBallot"
                | "GroupNonUniformArithmetic",
            ] if subgroup => {}
            ["OpCapability", cap] => {
                caps.insert(*cap);
            }
            [_, "=", "OpTypeInt" | "OpTypeFloat", width, ..] if *width != "32" => {
                widths.insert(*width);
            }
            _ => {}
        }
    }
    ensure!(has_shader, "missing Shader capability in disassembly");
    ensure!(
        caps.is_empty() && widths.is_empty(),
        "unexpected capabilities {caps:?} or widths {widths:?}"
    );
    Ok(())
}

fn invoke(tool: &'static str, args: &[&str], module: &[u8]) -> Result<Output> {
    let mut cmd = Command::new(tool);
    cmd.args(args).stdin(process::stdin(module)?);
    match process::run(&mut cmd, "validating shader bank", None) {
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            Err(clap::Error::raw(
                clap::error::ErrorKind::MissingRequiredArgument,
                format!("{tool} is required on PATH (Khronos SPIRV-Tools or Vulkan SDK)"),
            )
            .into())
        }
        other => other,
    }
}

fn source(path: impl AsRef<std::path::Path>) -> Result<String> {
    Ok(fs::read_to_string(path.as_ref())
        .with_context(|| format!("reading {}", path.as_ref().display()))?
        .replace("\r\n", "\n"))
}

impl Options {
    pub fn run(self) -> Result<()> {
        let mut candidate = source(&self.bank)?;
        let modules = modules(&mut candidate).with_context(|| self.bank.display().to_string())?;
        if self.storage32 {
            let mut reference = source(DEFAULT)?;
            array(&mut reference, "static const uint32_t spirv_bank[]")?;
            ensure!(
                interface(candidate)? == interface(reference)?,
                "storage32 changed the default shader interface"
            );
        }
        let mut failed = 0;
        for m in &modules {
            let result = invoke("spirv-val", &["--target-env", "vulkan1.1", "-"], &m.bytes)?;
            if !result.status.success() {
                failed += 1;
                eprintln!(
                    "{} at word {} ({})\n{}{}",
                    m.name,
                    m.offset,
                    result.status,
                    String::from_utf8_lossy(&result.stdout),
                    String::from_utf8_lossy(&result.stderr)
                );
            } else if self.storage32 {
                let result = invoke("spirv-dis", &["--raw-id", "-"], &m.bytes)?;
                if !result.status.success() {
                    bail!(
                        "{}: spirv-dis failed ({})\n{}",
                        m.name,
                        result.status,
                        String::from_utf8_lossy(&result.stderr)
                    );
                }
                storage_limits(std::str::from_utf8(&result.stdout)?, m.subgroup_only)
                    .with_context(|| m.name.clone())?;
            }
        }
        println!(
            "Vulkan 1.1 SPIR-V validation: {} modules, {failed} failed",
            modules.len()
        );
        ensure!(failed == 0, "shader validation failed");
        Ok(())
    }
}

#[cfg(test)]
mod tests;
