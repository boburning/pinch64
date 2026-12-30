// SPDX-License-Identifier: GPL-3.0-or-later

//! Reconstruct a symbol map from the observed program. Placement binds
//! retired pairs to the image. Calls, control flow and (optionally) sweeping
//! give function boundaries. The resulting map goes back through the normal
//! reader and scorer. Neither inferred nor observed functions are validated.

mod control;
mod discovery;
mod placement;
mod render;
mod sweep;

use crate::{
    CodeMap, LIMIT, Relocation, RetireRecord, big_endian, digest,
    record::Pair,
    share::{fraction, score},
};
use anyhow::{Result, anyhow, ensure};
use control::Body;
use placement::{Image, Placement};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

// Scanner bounds can lie just outside the guest address space. Guest branch
// arithmetic wraps explicitly in control::classify.
type Address = i64;
type Counts = BTreeMap<Pair, u64>;
type Spans = BTreeMap<Address, Address>;
const END: Address = 1 << 32;
const LONGEST: Address = 0x40000;
const REACH: Address = 0x40000;
const PADDING: Address = 0x40;
const ROUNDS: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Sweep {
    #[default]
    On,
    Off,
    Checked,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BuildOptions {
    pub derived_image: bool,
    pub sweep: Sweep,
}

struct Combined {
    cartridge: String,
    counts: Counts,
    targets: BTreeSet<Pair>,
    retired: u64,
    skipped: u64,
}

impl Combined {
    fn merge(records: &[RetireRecord], image_sha: &str, derived: bool) -> Result<Self> {
        let mut counts = BTreeMap::new();
        let mut targets = BTreeSet::new();
        let mut retired = 0u64;
        let mut skipped = 0u64;
        let first = records
            .first()
            .ok_or_else(|| anyhow!("no retire records"))?;
        ensure!(
            derived || first.cartridge == image_sha,
            "a record is of another cartridge than the image"
        );
        for record in records {
            ensure!(
                record.cartridge == first.cartridge,
                "the records are of different cartridges"
            );
            retired = retired
                .checked_add(record.retired)
                .ok_or_else(|| anyhow!("the combined retired count exceeds 64 bits"))?;
            skipped = skipped
                .checked_add(record.idle_skipped)
                .ok_or_else(|| anyhow!("the combined idle count exceeds 64 bits"))?;
            for &(pc, word, count) in &record.instructions {
                *counts.entry((pc, word)).or_default() += count;
            }
            targets.extend(record.targets.iter().copied());
        }
        ensure!(retired > 0, "the records count no retired instruction");
        Ok(Self {
            cartridge: first.cartridge.clone(),
            counts,
            targets,
            retired,
            skipped,
        })
    }

    fn own_share(&self, map: &CodeMap, data: &[u8], placement: &Placement) -> (Value, Value) {
        let rows: Vec<_> = self
            .counts
            .iter()
            .map(|(&(pc, word), &n)| (pc, word, n))
            .collect();
        let targets: Vec<_> = self.targets.iter().copied().collect();
        let score = score(&rows, &targets, map, data);
        let unplaced = rows
            .iter()
            .zip(score.reasons)
            .filter_map(|(&(pc, word, n), reason)| {
                (reason.inside() && !placement.placed.contains_key(&(pc, word))).then_some(n)
            })
            .sum::<u64>();
        let mut own = json!({
            "inside":score.inside,"inside_masked":score.masked,
            "inside_unplaced":unplaced,"outside":score.outside
        });
        fraction(&mut own, "share", score.inside.into(), self.retired.into());
        fraction(
            &mut own,
            "share_exact",
            (score.inside - score.masked).into(),
            self.retired.into(),
        );
        (own, score.functions)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Basis {
    Observed,
    Call { trusted: bool },
    Retired,
    Swept,
}

impl Basis {
    fn name(self) -> &'static str {
        match self {
            Self::Observed => "call",
            Self::Call { .. } => "call_in_code",
            Self::Retired => "retired",
            Self::Swept => "after_function",
        }
    }
    fn called(self) -> bool {
        matches!(self, Self::Observed | Self::Call { .. })
    }
    fn trusted(self) -> bool {
        !matches!(self, Self::Swept | Self::Call { trusted: false })
    }
}

/// Working state for one distinct load delta. Separate from a published
/// Section because roots and even starts can be retracted during discovery.
struct Region<'a> {
    image: &'a Image,
    delta: Address,
    strong: bool,
    low: Address,
    high: Address,
    retired: Vec<Address>,
    ran_at: HashSet<Address>,
    relocated: BTreeMap<Address, (u32, Relocation)>,
    linked: bool,
    starts: BTreeMap<Address, Basis>,
    done: HashMap<Address, (Address, Vec<Address>)>,
    functions: HashMap<Address, Body>,
    roots: HashMap<Address, BTreeSet<Address>>,
    named: Option<Vec<(Address, usize)>>,
    taken: HashSet<Address>,
    swept: HashSet<sweep::Gap>,
    twice: bool,
}

impl<'a> Region<'a> {
    fn new(image: &'a Image, delta: Address, strong: bool, mut pairs: Vec<Pair>) -> Self {
        pairs.sort_unstable();
        let mut retired = Vec::new();
        let mut relocated = BTreeMap::new();
        for (pc, word) in pairs {
            let pc = Address::from(pc);
            if retired.last() != Some(&pc) {
                retired.push(pc);
            }
            if let Some(placement::Hit::Relocated(kind)) = image.holds(pc + delta, word) {
                relocated.entry(pc).or_insert((word, kind));
            }
        }
        Self {
            image,
            delta,
            strong,
            low: retired[0],
            high: retired.last().unwrap() + 4,
            ran_at: retired.iter().copied().collect(),
            retired,
            linked: relocated
                .values()
                .any(|&(_, kind)| kind == Relocation::Jump),
            relocated,
            starts: BTreeMap::new(),
            done: HashMap::new(),
            functions: HashMap::new(),
            roots: HashMap::new(),
            named: None,
            taken: HashSet::new(),
            swept: HashSet::new(),
            twice: false,
        }
    }

    fn code(&self, pc: Address) -> Option<u32> {
        self.relocated
            .get(&pc)
            .map(|&(word, _)| word)
            .or_else(|| self.image.at(pc + self.delta))
    }
}

/// Build the map as N64Recomp symbol TOML and return summary counts. Bytes
/// matter: private fallback receipts identify the complete map and plan by SHA.
pub fn build(
    records: &[RetireRecord],
    data: &[u8],
    options: BuildOptions,
) -> Result<(String, Value)> {
    big_endian(data)?;
    let image_sha = digest(data);
    let merged = Combined::merge(records, &image_sha, options.derived_image)?;
    let image = Image::new(data, &merged.counts);
    let placement = placement::place(&image, &merged.counts);
    ensure!(
        !placement.placed.is_empty(),
        "the image holds none of the retired code where it ran"
    );
    let mut by_delta: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (&pair, &delta) in &placement.placed {
        by_delta.entry(delta).or_default().push(pair);
    }
    let mut regions: Vec<_> = by_delta
        .into_iter()
        .map(|(delta, pairs)| Region::new(&image, delta, placement.strong.contains(&delta), pairs))
        .collect();
    let mut unplaced_targets = 0;
    for &pair in &merged.targets {
        if let Some(delta) = placement.placed.get(&pair) {
            let i = regions.binary_search_by_key(delta, |r| r.delta).unwrap();
            regions[i].starts.insert(pair.0.into(), Basis::Observed);
        } else {
            unplaced_targets += 1;
        }
    }
    regions.sort_unstable_by_key(|r| (r.low, r.delta));
    discovery::grow(&mut regions);
    let mut rounds = 0;
    while rounds < ROUNDS && options.sweep != Sweep::Off && sweep::sweep(&mut regions) {
        discovery::grow(&mut regions);
        rounds += 1;
    }
    let (text, listed) = render::render(&regions, options.sweep == Sweep::Checked)?;
    ensure!(text.len() <= LIMIT, "the generated map is too large");
    let map = CodeMap::parse(text.as_bytes())?;
    let (own, functions) = merged.own_share(&map, data, &placement);
    let mut absent = 0;
    let mut absent_retired = 0;
    for (&pair, &n) in &merged.counts {
        if image.absent(pair.1) && !placement.placed.contains_key(&pair) {
            absent += 1;
            absent_retired += n;
        }
    }
    let summary = json!({
        "format":"pinch64-map-build","version":2,"image_sha256":image_sha,
        "image": if merged.cartridge == image_sha {"cartridge"} else {"derived, unverified"},
        "records":records.len(),"retired":merged.retired,"idle_skipped":merged.skipped,
        "pairs":{"retired":merged.counts.len(),"anchored":placement.placed.len(),
            "relocated":regions.iter().map(|r|r.relocated.len()).sum::<usize>()},
        "absent_from_image":{"pairs":absent,"retired":absent_retired},
        "weak_placements":placement.weak,"settled":rounds<ROUNDS,
        "swept":options.sweep != Sweep::Off, "sweep_checked":options.sweep == Sweep::Checked,
        "call_targets":{"recorded":merged.targets.len(),"unplaced":unplaced_targets},
        "sections":{"mapped":map.sections().len(),"relocated":listed.relocated_sections},
        "functions":{"mapped":functions["mapped"],"call":listed.calls,"call_in_code":listed.inferred,
            "retired":listed.retired,"after_function":listed.swept,"bytes":listed.bytes,
            "smallest_bytes":functions["smallest_bytes"],"median_bytes":functions["median_bytes"]},
        "own_records":own,
    });
    Ok((text, summary))
}
