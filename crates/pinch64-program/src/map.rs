// SPDX-License-Identifier: GPL-3.0-or-later

//! N64Recomp symbol map (Context::from_symbol_file at 598ce208).
//! Offsets and lengths are bytes. Keep overlaps between sections (overlays),
//! reject them within each section, and never wrap guest addresses.

use crate::{LIMIT, big_endian};
use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;
use toml::Table;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Relocation {
    Hi16,
    Lo16,
    Jump,
    Data,
}

impl Relocation {
    pub(crate) const FIELDS: [Self; 3] = [Self::Hi16, Self::Lo16, Self::Jump];

    pub fn name(self) -> &'static str {
        match self {
            Self::Hi16 => "R_MIPS_HI16",
            Self::Lo16 => "R_MIPS_LO16",
            Self::Jump => "R_MIPS_26",
            Self::Data => "R_MIPS_32",
        }
    }

    pub(crate) fn parse(name: &str) -> Result<Self> {
        match name {
            "R_MIPS_HI16" => Ok(Self::Hi16),
            "R_MIPS_LO16" => Ok(Self::Lo16),
            "R_MIPS_26" => Ok(Self::Jump),
            "R_MIPS_32" => Ok(Self::Data),
            _ => bail!("a relocation has a type the format does not read"),
        }
    }

    /// Bits a loader can rewrite, only for opcodes that have this field.
    pub fn mask(self, word: u32) -> Option<u32> {
        let opcode = word >> 26;
        match self {
            Self::Hi16 if opcode == 0x0f => Some(0xffff),
            Self::Lo16
                if matches!(
                    opcode,
                    0x09 | 0x0d | 0x1a | 0x1b | 0x20
                        ..=0x2e | 0x31 | 0x35 | 0x37 | 0x39 | 0x3d | 0x3f
                ) =>
            {
                Some(0xffff)
            }
            Self::Jump if matches!(opcode, 2 | 3) => Some(0x03ff_ffff),
            Self::Data => Some(u32::MAX),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Match {
    Exact,
    Masked,
    Unverified,
}

pub(crate) fn agreement(stored: u32, word: u32, relocation: Option<Relocation>) -> Option<Match> {
    // R_MIPS_32 is a data word. Even apparent equality proves no instruction bit.
    if relocation == Some(Relocation::Data) {
        Some(Match::Unverified)
    } else if stored == word {
        Some(Match::Exact)
    } else if relocation?
        .mask(stored)
        .is_some_and(|mask| (stored ^ word) & !mask == 0)
    {
        Some(Match::Masked)
    } else {
        Some(Match::Unverified)
    }
}

#[derive(Debug)]
pub struct Function {
    pub name: String,
    pub start: u32,
    pub size: u32,
    pub basis: Option<String>,
}

impl Function {
    pub fn end(&self) -> u64 {
        u64::from(self.start) + u64::from(self.size)
    }
}

#[derive(Debug)]
pub struct Section {
    pub name: String,
    pub vram: u32,
    pub rom: Option<u32>,
    pub size: u32,
    pub functions: Vec<Function>,
    pub relocations: BTreeMap<u32, Relocation>,
}

impl Section {
    pub(crate) fn delta(&self) -> Option<i64> {
        Some(i64::from(self.rom?) - i64::from(self.vram))
    }

    pub(crate) fn offset(&self, at: u32) -> Option<usize> {
        (i64::from(at) + self.delta()?).try_into().ok()
    }

    pub(crate) fn stored(&self, pc: u32, image: &[u8]) -> Option<u32> {
        let offset = self.offset(pc)?;
        Some(u32::from_be_bytes(*image.get(offset..)?.first_chunk()?))
    }

    pub(crate) fn holds(&self, pc: u32, word: u32, image: &[u8]) -> Option<Match> {
        let relocation = self.relocations.get(&pc).copied();
        if relocation == Some(Relocation::Data) {
            return Some(Match::Unverified);
        }
        agreement(self.stored(pc, image)?, word, relocation)
    }
}

fn number(table: &Table, key: &str, what: &str) -> Result<u32> {
    table
        .get(key)
        .and_then(toml::Value::as_integer)
        .and_then(|n| n.try_into().ok())
        .ok_or_else(|| anyhow!("{what} has no {key} of 32 bits"))
}

fn string<'a>(table: &'a Table, key: &str, what: &str) -> Result<&'a str> {
    table
        .get(key)
        .and_then(toml::Value::as_str)
        .ok_or_else(|| anyhow!("{what} has no {key}"))
}

fn tables<'a>(table: &'a Table, key: &str, what: &str) -> Result<Vec<&'a Table>> {
    table
        .get(key)
        .and_then(toml::Value::as_array)
        .and_then(|items| items.iter().map(toml::Value::as_table).collect())
        .ok_or_else(|| anyhow!("{what} has no array of {key} tables"))
}

impl Section {
    fn read(table: &Table) -> Result<Self> {
        let name = string(table, "name", "a section")?.to_owned();
        let vram = number(table, "vram", "a section")?;
        let size = number(table, "size", "a section")?;
        let rom = table
            .contains_key("rom")
            .then(|| number(table, "rom", "a section"))
            .transpose()?;

        let mut relocations = BTreeMap::new();
        if table.contains_key("relocs") {
            for reloc in tables(table, "relocs", "a section")? {
                let kind = Relocation::parse(string(reloc, "type", "a relocation")?)?;
                number(reloc, "target_vram", "a relocation")?;
                let pc = number(reloc, "vram", "a relocation")?;
                ensure!(
                    relocations.insert(pc, kind).is_none(),
                    "two relocations name one address"
                );
            }
        }
        let mut functions = Vec::new();
        let mut intervals = Vec::new();
        for row in tables(table, "functions", "a section")? {
            let function = Function {
                name: string(row, "name", "a function")?.to_owned(),
                start: number(row, "vram", "a function")?,
                size: number(row, "size", "a function")?,
                basis: row
                    .get("basis")
                    .map(|v| v.as_str().unwrap_or_default().to_owned()),
            };
            ensure!(
                function.start.is_multiple_of(4)
                    && function.size.is_multiple_of(4)
                    && rom.is_none_or(|at| at % 4 == vram % 4),
                "a function is not word aligned"
            );
            ensure!(
                function.start >= vram && function.end() <= u64::from(vram) + u64::from(size),
                "a function lies outside its section"
            );
            ensure!(
                function.end() <= 1 << 32,
                "a function spans the end of guest memory"
            );
            if function.size != 0 {
                intervals.push((u64::from(function.start), function.end()));
            }
            functions.push(function);
        }
        intervals.sort_unstable();
        ensure!(
            intervals.windows(2).all(|pair| pair[0].1 <= pair[1].0),
            "two functions of a section overlap"
        );
        Ok(Self {
            name,
            vram,
            rom,
            size,
            functions,
            relocations,
        })
    }
}

#[derive(Debug)]
pub struct CodeMap {
    sections: Vec<Section>,
}

impl CodeMap {
    #[cfg(test)]
    pub(crate) fn of(sections: Vec<Section>) -> Self {
        Self { sections }
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let invalid = || anyhow!("the map is not valid TOML in UTF-8");
        let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
        let raw = toml::from_str::<Table>(text).map_err(|_| invalid())?;
        let sections = tables(&raw, "section", "the map")?
            .into_iter()
            .map(Section::read)
            .collect::<Result<_>>()?;
        Ok(Self { sections })
    }

    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    /// Write the exact line format read by the hybrid compiler. Distinct
    /// versions at the same address survive in map order. Empty functions
    /// are ignored and a function missing even one word contributes no line.
    pub fn plan(&self, image: &[u8]) -> Result<(String, Value)> {
        big_endian(image)?;
        let mut unique = HashSet::new();
        let mut plan = String::new();
        let (mut outside_image, mut words) = (0usize, 0usize);
        for section in &self.sections {
            for function in &section.functions {
                if function.size == 0 {
                    continue;
                }
                let Some(bytes) = section
                    .offset(function.start)
                    .and_then(|start| image.get(start..))
                    .and_then(|tail| tail.get(..function.size as usize))
                else {
                    outside_image += 1;
                    continue;
                };
                ensure!(bytes.len() / 4 * 9 <= LIMIT, "the native plan is too large");
                let mut line = format!("{:08x} ", function.start);
                for (index, bytes) in bytes.as_chunks::<4>().0.iter().enumerate() {
                    let pc = function.start + 4 * index as u32;
                    let word = u32::from_be_bytes(*bytes);
                    if index != 0 {
                        line.push(',');
                    }
                    write!(line, "{word:08x}")?;
                    match section
                        .relocations
                        .get(&pc)
                        .and_then(|kind| kind.mask(word))
                    {
                        Some(0xffff) => line.push('h'),
                        Some(0x03ff_ffff) => line.push('j'),
                        Some(u32::MAX) => line.push('x'),
                        _ => {}
                    }
                }
                if !unique.contains(&line) {
                    ensure!(
                        plan.len() + line.len() < LIMIT,
                        "the native plan is too large"
                    );
                    writeln!(plan, "{line}")?;
                    unique.insert(line);
                    words += bytes.len() / 4;
                }
            }
        }
        Ok((
            plan,
            json!({"functions":unique.len(),"words":words,"outside_image":outside_image}),
        ))
    }
}

/// A sorted function index with its current overlays. Consumers walk
/// ascending PCs, so a function can enter and leave the active set once.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) struct Span {
    pub start: u32,
    pub end: u64,
    pub section: usize,
    index: usize,
}

pub(crate) struct Coverage {
    spans: std::vec::IntoIter<Span>,
    active: Vec<Span>,
}

impl Coverage {
    pub fn new(map: &CodeMap) -> Self {
        let mut spans: Vec<_> = map
            .sections
            .iter()
            .enumerate()
            .flat_map(|(section, s)| {
                s.functions.iter().enumerate().map(move |(index, f)| Span {
                    start: f.start,
                    end: f.end(),
                    section,
                    index,
                })
            })
            .collect();
        spans.sort_unstable();
        Self {
            spans: spans.into_iter(),
            active: Vec::new(),
        }
    }

    pub fn at(&mut self, pc: u32) -> &[Span] {
        while self
            .spans
            .as_slice()
            .first()
            .is_some_and(|span| span.start <= pc)
        {
            self.active.push(self.spans.next().unwrap());
        }
        self.active.retain(|span| span.end > u64::from(pc));
        &self.active
    }
}
