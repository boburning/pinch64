// SPDX-License-Identifier: GPL-3.0-or-later

//! Optional, descriptive annotation. A PC can have different mappings over
//! time. Never infer a test, a skip or a live function from a static name.

use crate::{layout::first_elf, process};
use pinch64_artifacts::{cartridge::MAX_BYTES, digest, parse_json, read_input};
use serde_json::Value;
use std::{path::Path, process::Command};

const KSEG0: std::ops::Range<u64> = 0xffff_ffff_8000_0000..0xffff_ffff_8080_0000;

#[derive(Debug, PartialEq)]
struct Location {
    name: String,
    displacement: u64,
    offset: u64,
}

fn locate(headers: &Value, image: &[u8], elf: usize, pc: u64, word: [u8; 4]) -> Option<Location> {
    let file = image.get(elf..)?;
    let header = &headers["ElfHeader"];
    let entry =
        u64::from(u32::from_be_bytes(image.get(8..12)?.try_into().ok()?)) | 0xffff_ffff_0000_0000;
    if !KSEG0.contains(&entry)
        || header["Entry"] != entry
        || header["Machine"]["Name"] != "EM_MIPS"
        || header["Type"] != "Executable (0x2)"
        || !KSEG0.contains(&pc)
        || !pc.is_multiple_of(4)
    {
        return None;
    }

    // Check *all* loads, including zero fill. Require exactly one mapping
    // of the four bytes to file-backed executable memory.
    let mut mapping = None;
    for row in headers["ProgramHeaders"].as_array()? {
        let load = &row["ProgramHeader"];
        if load["Type"]["Name"].as_str()? != "PT_LOAD" {
            continue;
        }
        let base = load["VirtualAddress"].as_u64()?;
        let memory = load["MemSize"].as_u64()?;
        let end = base.checked_add(memory)?;
        let size = load["FileSize"].as_u64()?;
        let start = load["Offset"].as_u64()?;
        if load["PhysicalAddress"] != base
            || base < KSEG0.start
            || end > KSEG0.end
            || size > memory
            || start.checked_add(size)? > file.len() as u64
        {
            return None;
        }
        if base < pc + 4 && pc < end {
            if mapping.is_some() || load["Flags"]["Value"] != 5 || pc < base || pc + 4 > base + size
            {
                return None;
            }
            mapping = Some((base, base + size, start + (pc - base)));
        }
    }
    let (base, end, offset) = mapping?;
    if file.get(offset as usize..)?.get(..4)? != word {
        return None;
    }

    let mut function = None;
    for row in headers["Symbols"].as_array()? {
        let symbol = &row["Symbol"];
        if symbol["Type"]["Name"].as_str()? != "Function" {
            continue;
        }
        let start = symbol["Value"].as_u64()?;
        let finish = start.checked_add(symbol["Size"].as_u64()?)?;
        if start < pc + 4 && pc < finish {
            if function.is_some() || start > pc || finish < pc + 4 || !start.is_multiple_of(4) {
                return None;
            }
            function = Some((symbol, start, finish));
        }
    }
    let (symbol, start, finish) = function?;
    let name = symbol["Name"]["Name"].as_str()?;
    let index = symbol["Section"]["Value"].as_u64()?;
    let mut sections = headers["Sections"]
        .as_array()?
        .iter()
        .map(|r| &r["Section"])
        .filter(|s| s["Index"] == index);
    let section = sections.next()?;
    let address = section["Address"].as_u64()?;
    let limit = address.checked_add(section["Size"].as_u64()?)?;
    if sections.next().is_some()
        || name.is_empty()
        || name.contains('\u{fffd}')
        || section["Type"]["Name"] != "SHT_PROGBITS"
        || section["Flags"]["Value"] != 6
        || address < base
        || address > start
        || finish > limit
        || limit > end
        || section["Offset"].as_u64()?.checked_add(pc - address)? != offset
    {
        return None;
    }
    Some(Location {
        name: name.to_owned(),
        displacement: pc - start,
        offset: elf as u64 + offset,
    })
}

fn candidate(
    report: &Value,
    image: &[u8],
    reader: impl FnOnce(&[u8]) -> Option<Value>,
) -> Option<Location> {
    let halt = &report["halt"];
    if halt["kind"] != "unsupported_instruction" {
        return None;
    }
    let detail = halt["detail"].as_str()?.strip_prefix("word 0x")?;
    let pc = u64::from_str_radix(halt["pc"].as_str()?.strip_prefix("0x")?, 16).ok()?;
    if detail.len() != 8
        || !detail.bytes().all(|c| c.is_ascii_hexdigit())
        || pc % 4 != 0
        || report["cartridge_sha256"] != digest(image)
    {
        return None;
    }
    let word = u32::from_str_radix(detail, 16).ok()?.to_be_bytes();
    let elf = first_elf(image)?;
    if !image[elf..].starts_with(b"\x7fELF\x02\x02") {
        return None;
    }
    let records = reader(&image[elf..])?;
    let [headers] = records.as_array()?.as_slice() else {
        return None;
    };
    locate(headers, image, elf, pc, word)
}

fn read_headers(reader: &Path, elf: &[u8]) -> Option<Value> {
    let result = process::run(
        Command::new(reader)
            .args([
                "--headers",
                "--symbols",
                "--demangle",
                "--elf-output-style=JSON",
                "-",
            ])
            .stdin(process::stdin(elf).ok()?),
        "reading the embedded ELF",
        Some(15),
    )
    .ok()?;
    if !result.status.success() || !result.stderr.is_empty() {
        return None;
    }
    parse_json(&result.stdout).ok()
}

pub fn explain(reader: Option<&Path>, report: &Value, rom: &Path) {
    let Some(reader) = reader else {
        return;
    };
    let location = read_input(rom, MAX_BYTES)
        .ok()
        .and_then(|image| candidate(report, &image, |elf| read_headers(reader, elf)));
    if let Some(Location {
        name,
        displacement,
        offset,
    }) = location
    {
        println!(
            "static candidate {} +{displacement:#x} at ROM offset {offset:#x} (SHA-256 {})",
            Value::String(name),
            report["cartridge_sha256"].as_str().unwrap()
        );
    } else {
        println!("no verified static location for this stop");
    }
}

#[cfg(test)]
mod tests;
