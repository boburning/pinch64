// SPDX-License-Identifier: GPL-3.0-or-later

//! `--symbols`: name guest addresses from a local big-endian MIPS ELF32.
//!
//! A name is reported as verified only when the symbol's loaded bytes in
//! the ELF equal the bytes in guest RDRAM, read without a CPU access, at the
//! same unmapped address. Every other case is reported with its reason, and
//! nothing here changes execution or the run's outcome.

use std::path::Path;

use pinch64_core::{CodeLine, Machine, PhysicalAddress, VirtualAddress};

/// The largest ELF read. libdragon builds with DWARF are a few MiB.
const MAX_ELF_BYTES: u64 = 256 << 20;

const PT_LOAD: u32 = 1;
const SHT_SYMTAB: u32 = 2;
const STT_OBJECT: u8 = 1;
const STT_FUNC: u8 = 2;
const EM_MIPS: u16 = 8;

struct Symbol {
    /// From the name's first byte to the end of its string table. The
    /// terminating NUL is found only for a reported symbol.
    name: std::ops::Range<usize>,
    start: u32,
    size: u32,
    function: bool,
}

struct Segment {
    start: u32,
    offset: usize,
    len: u32,
}

/// The symbols and loaded segments of one ELF.
pub struct Symbols {
    sha256: String,
    bytes: Vec<u8>,
    symbols: Vec<Symbol>,
    segments: Vec<Segment>,
}

/// What `--symbols` found for one guest address.
#[derive(serde::Serialize)]
pub struct Lookup {
    pub address: String,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<u32>,
}

impl Lookup {
    pub fn text(&self) -> String {
        match (&self.symbol, self.offset) {
            (Some(symbol), Some(offset)) => {
                format!("{symbol}+0x{offset:x} ({})", self.status.replace('_', " "))
            }
            _ => self.status.replace('_', " "),
        }
    }
}

/// Every unmapped function symbol compared with RDRAM, in address order.
#[derive(Default, serde::Serialize)]
pub struct Code {
    pub functions: usize,
    pub verified: usize,
    pub memory_differs: usize,
    pub not_loaded: usize,
    pub outside_ram: usize,
    pub first_differs: Option<Differs>,
}

#[derive(serde::Serialize)]
pub struct Differs {
    pub address: String,
    pub symbol: String,
}

impl Code {
    pub fn text(&self) -> String {
        let mut text = format!(
            "{} functions: {} verified, {} memory differs, {} not loaded, {} outside RAM",
            self.functions, self.verified, self.memory_differs, self.not_loaded, self.outside_ram
        );
        if let Some(first) = &self.first_differs {
            text += &format!("; first differs {} {}", first.address, first.symbol);
        }
        text
    }
}

/// Every recorded instruction-cache fill compared with the ELF.
#[derive(Default, serde::Serialize)]
pub struct Fills {
    pub lines: usize,
    /// Every word the ELF loads at the line equals the fill.
    pub matching: usize,
    /// A word the ELF loads at the line differs from the fill.
    pub differing: usize,
    /// The ELF loads nothing at the line's KSEG0 address.
    pub outside_elf: usize,
    /// The earliest fill that differs.
    pub first_differs: Option<FillDiffers>,
}

#[derive(serde::Serialize)]
pub struct FillDiffers {
    pub ticks: u64,
    /// The first differing word, named like any other address.
    pub word: Lookup,
}

impl Fills {
    pub fn text(&self) -> String {
        let mut text = format!(
            "{} lines: {} match the ELF, {} differ, {} outside the ELF",
            self.lines, self.matching, self.differing, self.outside_elf
        );
        if let Some(first) = &self.first_differs {
            text += &format!(
                "; first differs at tick {} {} {}",
                first.ticks,
                first.word.address,
                first.word.text()
            );
        }
        text
    }
}

/// Only KSEG0 and KSEG1 name RDRAM without the guest's TLB.
fn unmapped(address: u32) -> bool {
    (0x8000_0000..0xc000_0000).contains(&address)
}

/// Read `path`, or say why it cannot name anything.
pub fn read(path: &Path) -> Result<Symbols, String> {
    let bytes = crate::case::read_bounded(path, MAX_ELF_BYTES, "symbol file")
        .map_err(|error| error.to_string())?;
    let sha256 = pinch64_host::sha256_hex(&bytes);
    let (symbols, segments) = parse(&bytes).map_err(|why| format!("{}: {why}", path.display()))?;
    Ok(Symbols {
        sha256,
        bytes,
        symbols,
        segments,
    })
}

impl Symbols {
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// Name `address` and check the named bytes against guest RDRAM.
    pub fn lookup(&self, machine: &Machine, address: VirtualAddress) -> Lookup {
        let shown = crate::result::hex64(address.0);
        let lookup = |status, symbol: Option<&Symbol>, offset| Lookup {
            address: shown.clone(),
            status,
            symbol: symbol.map(|symbol| self.name(symbol)),
            offset,
        };
        // ELF32 addresses are the low half of a sign-extended guest address.
        let Ok(low) = i32::try_from(address.0 as i64) else {
            return lookup("outside_elf32", None, None);
        };
        let low = low as u32;
        let Some(symbol) = self.containing(low) else {
            return lookup("no_symbol", None, None);
        };
        let offset = low - symbol.start;
        lookup(self.check(machine, symbol), Some(symbol), Some(offset))
    }

    /// Compare every unmapped function's loaded bytes with guest RDRAM, so
    /// a stale ELF, an overlay or code changed in memory is reported.
    pub fn code(&self, machine: &Machine) -> Code {
        let mut code = Code::default();
        for symbol in self.unmapped_functions() {
            code.functions += 1;
            match self.check(machine, symbol) {
                "verified" => code.verified += 1,
                "not_loaded" => code.not_loaded += 1,
                "outside_ram" => code.outside_ram += 1,
                status => {
                    debug_assert_eq!(status, "memory_differs");
                    code.memory_differs += 1;
                    code.first_differs.get_or_insert_with(|| Differs {
                        address: crate::result::hex64(i64::from(symbol.start as i32) as u64),
                        symbol: self.name(symbol),
                    });
                }
            }
        }
        code
    }

    /// Compare each recorded fill with the bytes the ELF loads at the
    /// same KSEG0 address, so code that ran without being the ELF's is
    /// found with the guest time it first ran.
    pub fn fills(&self, machine: &Machine, lines: &[CodeLine]) -> Fills {
        let mut fills = Fills::default();
        let mut first: Option<(u64, u32)> = None;
        for line in lines {
            fills.lines += 1;
            let base = 0x8000_0000 | line.physical.0;
            let mut covered = false;
            let mut differs = None;
            for (index, word) in line.bytes.as_chunks::<4>().0.iter().enumerate() {
                let address = base + 4 * index as u32;
                let Some(expected) = self.loaded(address, 4) else {
                    continue;
                };
                covered = true;
                if expected != word.as_slice() {
                    differs.get_or_insert(address);
                }
            }
            match (covered, differs) {
                (false, _) => fills.outside_elf += 1,
                (true, None) => fills.matching += 1,
                (true, Some(address)) => {
                    fills.differing += 1;
                    let ticks = line.at.ticks();
                    if first.is_none_or(|(earliest, _)| ticks < earliest) {
                        first = Some((ticks, address));
                    }
                }
            }
        }
        fills.first_differs = first.map(|(ticks, address)| FillDiffers {
            ticks,
            word: self.lookup(machine, VirtualAddress(i64::from(address as i32) as u64)),
        });
        fills
    }

    /// Unmapped functions by address, each range once: an alias names the
    /// same bytes again.
    fn unmapped_functions(&self) -> Vec<&Symbol> {
        let mut functions: Vec<&Symbol> = self
            .symbols
            .iter()
            .filter(|symbol| symbol.function && unmapped(symbol.start))
            .collect();
        functions.sort_by_key(|symbol| (symbol.start, symbol.size));
        functions.dedup_by_key(|symbol| (symbol.start, symbol.size));
        functions
    }

    /// Whether the whole of `symbol`, so any offset in it, is in RDRAM as
    /// the ELF loads it.
    fn check(&self, machine: &Machine, symbol: &Symbol) -> &'static str {
        if !unmapped(symbol.start) {
            return "mapped_address";
        }
        let len = symbol.size;
        let Some(expected) = self.loaded(symbol.start, len) else {
            return "not_loaded";
        };
        match machine.observe_bytes(PhysicalAddress(symbol.start & 0x1fff_ffff), len as usize) {
            None => "outside_ram",
            Some(actual) if actual == expected => "verified",
            Some(_) => "memory_differs",
        }
    }

    fn name(&self, symbol: &Symbol) -> String {
        let name = &self.bytes[symbol.name.clone()];
        let len = name
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(name.len());
        String::from_utf8_lossy(&name[..len]).into_owned()
    }

    /// The smallest symbol that holds `address`, a function before data.
    fn containing(&self, address: u32) -> Option<&Symbol> {
        self.symbols
            .iter()
            .filter(|symbol| address >= symbol.start && address - symbol.start < symbol.size)
            .min_by_key(|symbol| (!symbol.function, symbol.size))
    }

    /// The file bytes one loaded segment places at `start..start + len`.
    fn loaded(&self, start: u32, len: u32) -> Option<&[u8]> {
        let segment = self.segments.iter().find(|segment| {
            let from = start.wrapping_sub(segment.start);
            from < segment.len && len <= segment.len - from
        })?;
        let from = segment.offset + (start - segment.start) as usize;
        self.bytes.get(from..from + len as usize)
    }
}

/// A big-endian reader that refuses to run past the file.
struct Elf<'a>(&'a [u8]);

impl Elf<'_> {
    fn field(&self, at: usize, len: usize) -> Result<u32, &'static str> {
        let bytes = self
            .0
            .get(at..at.checked_add(len).ok_or("truncated")?)
            .ok_or("truncated")?;
        Ok(bytes
            .iter()
            .fold(0, |value, &byte| value << 8 | u32::from(byte)))
    }

    fn u8(&self, at: usize) -> Result<u8, &'static str> {
        Ok(self.field(at, 1)? as u8)
    }

    fn u16(&self, at: usize) -> Result<u16, &'static str> {
        Ok(self.field(at, 2)? as u16)
    }

    fn u32(&self, at: usize) -> Result<u32, &'static str> {
        self.field(at, 4)
    }

    fn offset(&self, at: usize) -> Result<usize, &'static str> {
        Ok(self.u32(at)? as usize)
    }
}

/// ELF32, as libdragon and other N64 GCC toolchains link a program.
fn parse(bytes: &[u8]) -> Result<(Vec<Symbol>, Vec<Segment>), &'static str> {
    if bytes.get(..4) != Some(b"\x7fELF") {
        return Err("not an ELF file");
    }
    if bytes.get(4) != Some(&1) {
        return Err("not an ELF32 file");
    }
    if bytes.get(5) != Some(&2) {
        return Err("not big-endian");
    }
    let elf = Elf(bytes);
    if elf.u16(0x12)? != EM_MIPS {
        return Err("not a MIPS ELF");
    }
    let (phoff, shoff) = (elf.offset(0x1c)?, elf.offset(0x20)?);
    let (phentsize, phnum) = (usize::from(elf.u16(0x2a)?), usize::from(elf.u16(0x2c)?));
    let (shentsize, shnum) = (usize::from(elf.u16(0x2e)?), usize::from(elf.u16(0x30)?));
    // ELF32 header entries have fixed sizes, and each table lies in the file.
    if phentsize != 32 || shentsize != 40 {
        return Err("unexpected header entry size");
    }
    if phoff.saturating_add(phnum * phentsize) > bytes.len()
        || shoff.saturating_add(shnum * shentsize) > bytes.len()
    {
        return Err("header table past the end of the file");
    }

    let mut segments = Vec::new();
    for header in (0..phnum).map(|i| phoff + i * phentsize) {
        if elf.u32(header)? != PT_LOAD {
            continue;
        }
        let (offset, start, len) = (
            elf.offset(header + 4)?,
            elf.u32(header + 8)?,
            elf.u32(header + 0x10)?,
        );
        if offset
            .checked_add(len as usize)
            .is_none_or(|end| end > bytes.len())
        {
            return Err("segment past the end of the file");
        }
        segments.push(Segment { start, offset, len });
    }

    // Section header: type at 4, offset at 0x10, size at 0x14, link at 0x18.
    let section = |index: usize| -> Result<(u32, usize, usize, u32), &'static str> {
        let at = shoff + index * shentsize;
        Ok((
            elf.u32(at + 4)?,
            elf.offset(at + 0x10)?,
            elf.offset(at + 0x14)?,
            elf.u32(at + 0x18)?,
        ))
    };
    // A linked program has one symbol table. Each entry keeps only a range
    // of the file, so memory stays proportional to the file.
    let mut symbols = Vec::new();
    let table = (0..shnum)
        .map(section)
        .find(|header| header.as_ref().is_ok_and(|header| header.0 == SHT_SYMTAB));
    if let Some(table) = table {
        let (_, offset, size, link) = table?;
        if link as usize >= shnum {
            return Err("symbol table without a string table");
        }
        let (_, names, names_size, _) = section(link as usize)?;
        let names_end = names.checked_add(names_size).ok_or("truncated")?;
        if names_end > bytes.len() {
            return Err("string table past the end of the file");
        }
        let end = offset.checked_add(size).ok_or("truncated")?;
        // Symbol: name at 0, value at 4, size at 8, info at 12, section at 14.
        for at in (offset..end).step_by(16) {
            let (name, start, size) = (elf.offset(at)?, elf.u32(at + 4)?, elf.u32(at + 8)?);
            let (kind, shndx) = (elf.u8(at + 12)? & 0xf, elf.u16(at + 14)?);
            // A symbol must end within the 32-bit address space.
            if shndx == 0
                || size == 0
                || start.checked_add(size).is_none()
                || !matches!(kind, STT_FUNC | STT_OBJECT)
            {
                continue;
            }
            let from = names.saturating_add(name).min(names_end);
            symbols.push(Symbol {
                name: from..names_end,
                start,
                size,
                function: kind == STT_FUNC,
            });
        }
    }
    if symbols.is_empty() {
        return Err("no sized function or object symbols");
    }
    Ok((symbols, segments))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbols(entries: &[(&str, u32, u32)]) -> Symbols {
        let mut bytes = Vec::new();
        let mut symbols = Vec::new();
        for &(name, start, size) in entries {
            symbols.push(Symbol {
                name: bytes.len()..bytes.len() + name.len(),
                start,
                size,
                function: true,
            });
            bytes.extend_from_slice(name.as_bytes());
        }
        Symbols {
            sha256: String::new(),
            bytes,
            symbols,
            segments: Vec::new(),
        }
    }

    const CRASH_ELF: &[u8] = include_bytes!("../tests/fixtures/libdragon-crash/crash.elf");

    #[test]
    fn malformed_header_tables_are_rejected() {
        assert!(parse(CRASH_ELF).is_ok());
        // A zero section header size would revisit one table forever.
        let mut elf = CRASH_ELF.to_vec();
        elf[0x2e..0x30].copy_from_slice(&0u16.to_be_bytes());
        assert_eq!(parse(&elf).err(), Some("unexpected header entry size"));
        let mut elf = CRASH_ELF.to_vec();
        elf[0x30..0x32].copy_from_slice(&u16::MAX.to_be_bytes());
        assert_eq!(
            parse(&elf).err(),
            Some("header table past the end of the file")
        );
    }

    #[test]
    fn containment_never_wraps() {
        let table = symbols(&[
            ("high", 0xf000_0000, 0x0fff_ffff),
            ("code", 0x8000_e9c0, 0x20),
        ]);
        assert_eq!(table.name(table.containing(0x8000_e9c0).unwrap()), "code");
        assert_eq!(table.name(table.containing(0xffff_fffe).unwrap()), "high");
        assert!(table.containing(0x8000_e9e0).is_none());
        assert!(table.containing(0x7fff_ffff).is_none());
    }

    #[test]
    fn aliases_count_once_in_any_order() {
        let table = symbols(&[
            ("a", 0x8000_0000, 0x10),
            ("b", 0x8000_0000, 0x20),
            ("c", 0x8000_0000, 0x10),
            ("mapped", 0x0040_0000, 0x10),
        ]);
        let ranges: Vec<_> = table
            .unmapped_functions()
            .iter()
            .map(|symbol| (symbol.start, symbol.size))
            .collect();
        assert_eq!(ranges, [(0x8000_0000, 0x10), (0x8000_0000, 0x20)]);
    }

    #[test]
    fn the_smallest_function_wins() {
        let table = symbols(&[("outer", 0x8000_0000, 0x100), ("inner", 0x8000_0040, 0x10)]);
        assert_eq!(table.name(table.containing(0x8000_0044).unwrap()), "inner");
        assert_eq!(table.name(table.containing(0x8000_0050).unwrap()), "outer");
    }
}
