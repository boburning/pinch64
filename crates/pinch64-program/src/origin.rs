// SPDX-License-Identifier: GPL-3.0-or-later

//! Classify observed instruction-cache fills against PI writes and the
//! cartridge. A line found elsewhere in the image is weaker evidence than
//! a matching load at that physical address. Store/ROM observations are
//! independent evidence and may be absent on records from older observers.

use crate::{parse_json, record::unsigned};
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::BufRead,
    ops::Bound::Excluded,
};

const ROM: u32 = 0x1000_0000;
const ROM_END: u32 = 0x1fc0_0000;
const BYTES: usize = 32;
const WORDS: usize = BYTES / 4;

#[derive(Clone, Copy, PartialEq, Eq, Ord, PartialOrd, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Class {
    CartridgeDirect,
    LoadedVerbatim,
    LoadedDiffers,
    PartlyLoaded,
    ImageElsewhere,
    NotInImage,
}

fn counts() -> BTreeMap<Class, usize> {
    use Class::*;
    [
        CartridgeDirect,
        LoadedVerbatim,
        LoadedDiffers,
        PartlyLoaded,
        ImageElsewhere,
        NotInImage,
    ]
    .into_iter()
    .map(|class| (class, 0))
    .collect()
}

type Bytes = [u8; BYTES];
type Stores = [Option<u32>; WORDS];
type Extent = (u64, u64);

struct Load {
    ticks: u64,
    cartridge: u32,
    dram: u32,
    length: u32,
}

impl Load {
    /// An odd PI length rounds up unless one short buffer holds it all.
    /// Unaligned writes may cross a row boundary. Conservatively invalidate
    /// eight more bytes, without claiming to know their source.
    fn written(&self) -> u64 {
        let length = u64::from(self.length);
        if !self.dram.is_multiple_of(8) {
            length + 8
        } else if length < 127 && self.length <= 0x800 - self.dram % 0x800 {
            length
        } else {
            length + (length & 1)
        }
    }
}

struct Line {
    ticks: u64,
    physical: u32,
    data: Bytes,
    stores: Option<Stores>,
}

#[derive(Default)]
struct Record {
    loads: Vec<Load>,
    lines: Vec<Line>,
    reads: BTreeMap<u32, Vec<Extent>>,
    coverage: [usize; WORDS + 1],
    versions: HashMap<(u32, Bytes), bool>,
}

fn address(value: &Value) -> Result<u32> {
    let error = || anyhow!("expected a 32-bit hex address");
    let s = value.as_str().ok_or_else(error)?;
    let digits = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    ensure!(
        !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_hexdigit()),
        error()
    );
    u32::from_str_radix(digits, 16).map_err(|_| error())
}

fn stores(value: &Value) -> Result<Stores> {
    let words = value
        .as_array()
        .filter(|v| v.len() == WORDS)
        .ok_or_else(|| anyhow!("stores names {WORDS} words"))?;
    let mut result = [None; WORDS];
    for (slot, pc) in result.iter_mut().zip(words) {
        if !pc.is_null() {
            *slot = Some(address(pc)?);
        }
    }
    Ok(result)
}

/// Check each named word independently. Neighbors can come from different
/// loads, and their cartridge sources need not be aligned.
fn rom_words(value: &Value, data: &Bytes, image: &[u8]) -> Result<usize> {
    let words = value
        .as_array()
        .filter(|v| v.len() == WORDS)
        .ok_or_else(|| anyhow!("rom names {WORDS} words"))?;
    let mut count = 0;
    for (pc, bytes) in words.iter().zip(data.as_chunks::<4>().0) {
        if pc.is_null() {
            continue;
        }
        ensure!(
            pc.as_str()
                .is_some_and(|s| s.len() == 10 && s.starts_with("0x")),
            "a rom word needs a hex address or null"
        );
        let pc = address(pc)?;
        ensure!(
            (ROM..=ROM_END - 4).contains(&pc),
            "a rom word lies outside the image"
        );
        let offset = (pc - ROM) as usize;
        let stored = image
            .get(offset..offset + 4)
            .ok_or_else(|| anyhow!("a rom word lies outside the image"))?;
        ensure!(stored == bytes, "a rom word does not match the image");
        count += 1;
    }
    Ok(count)
}

impl Record {
    fn entry(&mut self, entry: &Value, image: &[u8]) -> Result<()> {
        let mut kinds = ["load", "read", "line"]
            .into_iter()
            .filter(|k| entry.get(*k).is_some());
        let error = || anyhow!("expected exactly one read, load or line");
        let kind = kinds.next().ok_or_else(error)?;
        ensure!(kinds.next().is_none(), error());
        let item = &entry[kind];
        let ticks = unsigned(&item["ticks"], "ticks")?;
        if kind != "line" {
            let length: u32 = unsigned(&item["length"], "length")?;
            ensure!(length > 0, "expected a positive length");
            let cartridge = address(&item["cartridge"])?;
            if kind == "load" {
                let dram = address(&item["dram"])?;
                self.loads.push(Load {
                    ticks,
                    cartridge,
                    dram,
                    length,
                });
            } else {
                let start = u64::from(cartridge);
                self.reads
                    .entry(address(&item["pc"])?)
                    .or_default()
                    .push((start, start + u64::from(length)));
            }
            return Ok(());
        }
        let physical = address(&item["physical"])?;
        let hex = item["bytes"]
            .as_str()
            .filter(|s| s.len() == BYTES * 2 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or_else(|| anyhow!("a code line holds {BYTES} bytes"))?;
        let mut data = [0; BYTES];
        for (i, byte) in data.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap();
        }
        let stores = item.get("stores").map(stores).transpose()?;
        if let Some(rom) = item.get("rom") {
            ensure!(stores.is_some(), "rom needs a line with stores");
            ensure!(
                physical.is_multiple_of(BYTES as u32),
                "rom needs an aligned 32-bit line address"
            );
            let words = rom_words(rom, &data, image)?;
            self.coverage[words] += 1;
            // Partial fills observed separately never prove a complete fill.
            *self.versions.entry((physical, data)).or_default() |= words == WORDS;
        }
        self.lines.push(Line {
            ticks,
            physical,
            data,
            stores,
        });
        Ok(())
    }
}

/// At each cut store the offset from DRAM to image, or an explicit gap.
/// Each PI write replaces only intersecting boundaries and restores the
/// previous source on its right. Each inserted cut can be removed once.
#[derive(Default)]
struct LoadMap(BTreeMap<u64, Option<i64>>);

impl LoadMap {
    fn source(&self, at: u64) -> Option<i64> {
        self.0
            .range(..=at)
            .next_back()
            .and_then(|(_, offset)| *offset)
    }

    fn apply(&mut self, load: &Load, image_size: usize) {
        let size = load.written();
        let start = u64::from(load.dram);
        let end = start + size;
        let source = i64::from(load.cartridge) - i64::from(ROM);
        let valid =
            source >= 0 && source as u64 + size <= image_size as u64 && start.is_multiple_of(8);
        let after = self.source(end);
        self.0.extract_if(start..=end, |_, _| true).for_each(drop);
        self.0.insert(start, valid.then_some(source - start as i64));
        self.0.insert(end, after);
    }

    fn classify(&self, line: &Line, image: &[u8]) -> Option<Class> {
        let first = u64::from(line.physical);
        let end = first + BYTES as u64;
        let mut at = first;
        let mut source = self.source(at);
        let mut covered = 0;
        let mut matches = true;
        for (stop, next) in self
            .0
            .range((Excluded(first), Excluded(end)))
            .map(|(&address, &offset)| (address, offset))
            .chain([(end, None)])
        {
            if let Some(offset) = source {
                covered += stop - at;
                let index = (at as i64 + offset) as usize;
                matches &= image[index..index + (stop - at) as usize]
                    == line.data[(at - first) as usize..(stop - first) as usize];
            }
            source = next;
            at = stop;
        }
        match covered {
            0 => None,
            n if n < BYTES as u64 => Some(Class::PartlyLoaded),
            _ if matches => Some(Class::LoadedVerbatim),
            _ => Some(Class::LoadedDiffers),
        }
    }
}

impl Record {
    fn report(mut self, image: &[u8], window: u32) -> Result<Value> {
        let with_stores = self.lines.first().is_some_and(|line| line.stores.is_some());
        ensure!(
            self.lines
                .iter()
                .all(|line| line.stores.is_some() == with_stores),
            "some lines name stores and others do not"
        );
        ensure!(
            self.reads.is_empty() || with_stores,
            "reads need a record with stored lines"
        );
        let lines = self.lines.len();
        let loads = self.loads.len();
        let mut report = json!({"lines":lines,"loads":loads});
        if !self.versions.is_empty() {
            let coverage = self.coverage;
            ensure!(
                coverage.iter().sum::<usize>() == lines,
                "some lines name rom words and others do not"
            );
            report["rom"] = json!({
                "words":coverage.iter().enumerate().map(|(n,count)|n*count).sum::<usize>(),
                "complete_lines":coverage[WORDS],"partial_lines":lines-coverage[WORDS]-coverage[0],
                "versions":self.versions.len(),"image_versions":self.versions.values().filter(|v|**v).count()
            });
        }
        self.loads.sort_by_key(|load| load.ticks);
        self.lines.sort_by_key(|line| line.ticks);
        let mut pending = self.loads.into_iter().peekable();
        let mut active = LoadMap::default();
        let mut producers = BTreeMap::<u32, usize>::new();
        let mut totals = counts();
        let mut written = counts();
        let mut uncovered = HashMap::<Bytes, (usize, usize)>::new();
        for line in self.lines {
            let mut all = false;
            if let Some(stores) = line.stores {
                all = stores.iter().all(Option::is_some);
                for pc in stores.into_iter().flatten() {
                    *producers.entry(pc).or_default() += 1;
                }
            }
            let class = if (ROM..ROM_END).contains(&line.physical) {
                Some(Class::CartridgeDirect)
            } else {
                // At a shared tick a load precedes a fill, even if the file
                // came from a restore and required a stable sort.
                while let Some(load) = pending.next_if(|load| load.ticks <= line.ticks) {
                    active.apply(&load, image.len());
                }
                active.classify(&line, image)
            };
            if let Some(kind) = class {
                *totals.entry(kind).or_default() += 1;
                *written.entry(kind).or_default() += usize::from(all);
            } else {
                let pair = uncovered.entry(line.data).or_default();
                pair.0 += 1;
                pair.1 += usize::from(all);
            }
        }
        // One aligned pass independent of the number of distinct gaps.
        let mut missing: HashSet<_> = uncovered.keys().copied().collect();
        for slice in image.windows(BYTES).step_by(4) {
            if missing.is_empty() {
                break;
            }
            missing.remove(slice);
        }
        for (line, (count, stored)) in uncovered {
            let kind = if missing.contains(&line) {
                Class::NotInImage
            } else {
                Class::ImageElsewhere
            };
            *totals.entry(kind).or_default() += count;
            *written.entry(kind).or_default() += stored;
        }
        report["classes"] = json!(totals);
        if with_stores {
            let mut ranked: Vec<_> = producers.iter().collect();
            ranked.sort_by_key(|&(_, words)| std::cmp::Reverse(*words));
            let ranked: Vec<_> = ranked
                .into_iter()
                .map(|(pc, words)| json!({"pc":hex(*pc),"words":words}))
                .collect();
            report["stores"] = json!({"written_lines":written,"words":producers.values().sum::<usize>(),"producers":ranked});
            report["inputs"] = inputs(producers, self.reads, window);
        }
        Ok(report)
    }
}

fn hex(pc: u32) -> String {
    format!("0x{pc:08X}")
}

fn merge(mut extents: Vec<Extent>) -> (Vec<Extent>, u64) {
    extents.sort_unstable();
    let mut merged = Vec::<Extent>::new();
    for (start, end) in extents {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    let total = merged.iter().map(|(start, end)| end - start).sum();
    (merged, total)
}

/// Group nearby producer PCs into candidate routines, linking CPU reads
/// by distance only. This does not claim that a particular read caused a store.
fn inputs(
    producers: BTreeMap<u32, usize>,
    reads: BTreeMap<u32, Vec<Extent>>,
    window: u32,
) -> Value {
    let stores: Vec<_> = producers.keys().copied().collect();
    let mut routines = Vec::new();
    for group in stores.chunk_by(|a, b| b - a <= window) {
        let low = group[0].saturating_sub(window);
        let high = group.last().unwrap().saturating_add(window);
        let linked = reads.range(low..=high);
        let read_pcs: Vec<_> = linked.clone().map(|(&pc, _)| hex(pc)).collect();
        let (extents, span) = merge(linked.flat_map(|(_, v)| v.iter().copied()).collect());
        let words = group.iter().map(|pc| producers[pc]).sum::<usize>();
        let extents: Vec<_> = extents
            .into_iter()
            .map(|(start, end)| json!({"cartridge":format!("0x{start:08X}"),"length":end-start}))
            .collect();
        routines.push(
            json!({"store_pcs":group.iter().copied().map(hex).collect::<Vec<_>>(),
            "words":words,"read_pcs":read_pcs,"span_bytes":span,"extents":extents}),
        );
    }
    routines.sort_by_key(|routine| std::cmp::Reverse(routine["words"].as_u64().unwrap()));
    let all: Vec<_> = reads.values().flatten().copied().collect();
    let count = all.len();
    let (_, total) = merge(all);
    json!({"window":window,"reads":count,"read_pcs":reads.len(),"span_bytes":total,"routines":routines})
}

/// Analyze a stream of JSON lines. Code records may exceed the size bound
/// on a single JSON document. Errors name a record line, never its data.
pub fn code_origin(reader: impl BufRead, image: &[u8], window: u32) -> Result<Value> {
    ensure!(
        image.starts_with(&[0x80, 0x37, 0x12, 0x40]),
        "expected a big-endian z64 image, convert v64 or n64 first"
    );
    let mut record = Record::default();
    for (i, line) in reader.split(b'\n').enumerate() {
        let bytes = line.map_err(|_| anyhow!("could not read the code record"))?;
        parse_json(&bytes)
            .and_then(|entry| record.entry(&entry, image))
            .map_err(|e| anyhow!("record line {}: {e}", i + 1))?;
    }
    record.report(image, window)
}
